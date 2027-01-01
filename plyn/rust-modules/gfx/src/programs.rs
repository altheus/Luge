//! One startup batch on the context thread. Only owned bytes leave it.
//! A miss follows exactly the existing program's compile and link policy.
mod disk;
use crate::gl_boundary::gl_imports;
use disk::{Disk, Key};
use plx_base::sha256::Sha256;
use std::cell::RefCell;
#[cfg(not(any(test, feature = "test-support")))]
use std::ffi::c_char;
use std::ffi::{c_void, CStr};

gl_imports! {
    fn glGetString(name: u32) -> *const c_char; std::ptr::null();
    fn glGetIntegerv(name: u32, values: *mut i32); ();
    fn glGetProgramiv(program: u32, name: u32, value: *mut i32); ();
    fn glCreateProgram() -> u32; 0;
    fn glDeleteProgram(program: u32); ();
    fn glGetError() -> u32; 0;
}

type Load = unsafe extern "C" fn(u32, u32, *const c_void, i32);
type Get = unsafe extern "C" fn(u32, i32, *mut i32, *mut u32, *mut c_void);
type Hint = unsafe extern "C" fn(u32, u32, i32);

struct Batch {
    disk: Disk,
    driver: Key,
    formats: Vec<i32>,
    load: Load,
    get: Get,
    hint: Hint,
    entries: Vec<(Key, u32, Vec<u8>)>,
    changed: bool,
    failed: bool,
}

thread_local! {
    static BATCH: RefCell<Option<Batch>> = const { RefCell::new(None) };
    static SAVE: RefCell<Option<Batch>> = const { RefCell::new(None) };
}

fn identity(driver: &Key, parts: &[&CStr]) -> Key {
    let mut hash = Sha256::new();
    hash.update(b"program-v1");
    hash.update(driver);
    for part in parts {
        hash.update(part.to_bytes_with_nul());
    }
    hash.finish()
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "arm", feature = "sim"),
    not(any(test, feature = "test-support"))
))]
unsafe fn probe() -> Option<Batch> {
    extern "C" {
        fn SDL_GL_GetProcAddress(name: *const c_char) -> *mut c_void;
    }
    let symbol = |name: &CStr| {
        let p = SDL_GL_GetProcAddress(name.as_ptr());
        (!p.is_null()).then_some(p)
    };
    let string = |name| {
        let p = glGetString(name);
        (!p.is_null()).then(|| CStr::from_ptr(p))
    };
    let version = string(0x1F02)?;
    if !version.to_bytes().starts_with(b"OpenGL ES 3.")
        && !(cfg!(feature = "sim")
            && version.to_bytes().starts_with(b"4.")
            && version.to_bytes().get(2)? >= &b'1')
    {
        return None;
    }
    #[cfg(feature = "sim")]
    if plx_base::surface::render_scale() != 1 {
        return None;
    }
    let mut count = 0;
    glGetIntegerv(0x87FE, &mut count);
    if !(1..=64).contains(&count) {
        return None;
    }
    let mut formats = vec![0; count as usize];
    glGetIntegerv(0x87FF, formats.as_mut_ptr());
    if glGetError() != 0 {
        return None;
    }
    let driver = identity(
        &[0; 32],
        &[string(0x1F00)?, string(0x1F01)?, version, string(0x8B8C)?],
    );
    let load = std::mem::transmute::<*mut c_void, Load>(symbol(c"glProgramBinary")?);
    let get = std::mem::transmute::<*mut c_void, Get>(symbol(c"glGetProgramBinary")?);
    let hint = std::mem::transmute::<*mut c_void, Hint>(symbol(c"glProgramParameteri")?);
    #[cfg(feature = "sim")]
    let paths = [plx_base::paths::in_runtime_dir("program-cache")];
    #[cfg(not(feature = "sim"))]
    let paths = [
        "/media/developer",
        "/media/internal",
        "/media/developer/temp",
    ]
    .map(|root| {
        std::path::Path::new(root).join(format!(".{}-programs", plx_base::paths::app_id()))
    });
    let disk = paths.iter().find_map(|p| Disk::private(p).ok())?.guard()?;
    Some(Batch {
        disk,
        driver,
        formats,
        load,
        get,
        hint,
        entries: Vec::new(),
        changed: false,
        failed: false,
    })
}

/// Own the current thread's restore window across fallible GL setup.
#[must_use]
pub struct Startup(std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for Startup {
    fn drop(&mut self) {
        // Early returns abandon the incomplete batch and remove our marker.
        BATCH.take();
    }
}

pub fn begin() -> Startup {
    SAVE.take();
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "arm", feature = "sim"),
        not(any(test, feature = "test-support"))
    ))]
    BATCH.replace(unsafe { probe() });
    Startup(std::marker::PhantomData)
}

pub fn end(_startup: Startup) {
    // A cached program may fail on first use, even after a successful
    // restore. Keep the guard across drawing and presentation.
    SAVE.replace(BATCH.take());
}

/// The first interactive page has actually swapped without the cover.
/// This may be Home, sign-in or a PIN prompt, including after foregrounding.
pub fn uncovered() {
    if let Some(mut batch) = SAVE.take() {
        batch.disk.finish_loading();
        if batch.failed || (!batch.changed && batch.disk.count() == batch.entries.len()) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("program-save".into())
            .spawn(move || {
                let _ = batch.disk.save(batch.entries);
            });
    }
}

pub(crate) fn hint(program: u32) {
    BATCH.with_borrow(|slot| {
        if let Some(b) = slot {
            unsafe {
                (b.hint)(program, 0x8257, 1);
            }
        }
    })
}

pub(crate) fn restore(parts: &[&CStr]) -> Option<u32> {
    BATCH.with_borrow_mut(|slot| {
        let b = slot.as_mut()?;
        let key = identity(&b.driver, parts);
        let (format, data) = b.disk.read(&key)?;
        if !b.formats.contains(&(format as i32)) {
            return None;
        }
        unsafe {
            let p = glCreateProgram();
            if p == 0 {
                return None;
            }
            (b.load)(p, format, data.as_ptr().cast(), data.len() as i32);
            let mut ok = 0;
            glGetProgramiv(p, 0x8B82, &mut ok);
            if glGetError() != 0 || ok == 0 {
                glDeleteProgram(p);
                return None;
            }
            b.entries.push((key, format, data));
            Some(p)
        }
    })
}

pub(crate) fn remember(parts: &[&CStr], program: u32) {
    BATCH.with_borrow_mut(|slot| {
        let Some(b) = slot else { return };
        b.changed = true;
        unsafe {
            let mut size = 0;
            glGetProgramiv(program, 0x8741, &mut size);
            if glGetError() != 0 || !(1..=disk::LIMIT as i32).contains(&size) {
                b.failed = true;
                return;
            }
            let mut data = vec![0u8; size as usize];
            let (mut length, mut format) = (0, 0);
            (b.get)(
                program,
                size,
                &mut length,
                &mut format,
                data.as_mut_ptr().cast(),
            );
            if glGetError() != 0
                || !(1..=size).contains(&length)
                || !b.formats.contains(&(format as i32))
            {
                b.failed = true;
                return;
            }
            data.truncate(length as usize);
            b.entries.push((identity(&b.driver, parts), format, data));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_update_one_edit_rollback_and_competing_reader() {
        let path = std::env::temp_dir().join(format!("program-test-{}", std::process::id()));
        let open = || {
            let mut disk = Disk::private(&path).unwrap();
            disk.snapshot();
            disk
        };
        let key = |fragment: &CStr| identity(&[1; 32], &[c"0:a", c"", c"v", c"", fragment]);
        let (a, b, c) = (key(c"a"), key(c"b"), key(c"c"));
        let entry = |k| (k, 7, vec![1, 2, 3]);
        open().save(vec![entry(a), entry(b)]).unwrap();
        let old = open();
        assert_eq!(old.read(&a), Some((7, vec![1, 2, 3])));
        assert!(old.read(&b).is_some());
        assert!(old.read(&c).is_none());
        open().save(vec![entry(a), entry(c)]).unwrap();
        assert!(old.read(&b).is_some());
        let rollback = open();
        assert!(rollback.read(&a).is_some());
        assert!(rollback.read(&b).is_none());
        assert!(rollback.read(&c).is_some());
        assert!(rollback
            .read(&identity(&[2; 32], &[c"0:a", c"", c"v", c"", c"a"]))
            .is_none());
        let file = path.join("programs");
        let mut bytes = std::fs::read(&file).unwrap();
        let len = bytes.len();
        for pos in [40, 72, 76, len - 39, len - 35, len - 1] {
            bytes[pos] ^= 0x80;
            std::fs::write(&file, &bytes).unwrap();
            assert!(open().read(&c).is_none());
            assert!(open().read(&a).is_some());
            bytes[pos] ^= 0x80;
        }
        std::fs::write(&file, &bytes[..len - 1]).unwrap();
        assert!(open().read(&c).is_none());
        assert!(open().read(&a).is_some());
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("auth", &file).unwrap();
        assert!(open().read(&a).is_none());
        std::fs::remove_dir_all(path).unwrap();
    }
}

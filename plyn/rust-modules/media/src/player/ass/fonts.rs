//! The faces every subtitle renderer starts with, and the order it adds them (plan D6).
//!
//! libass here runs with no font provider: it finds a face by FAMILY NAME among the faces handed
//! to `plx_ass_add_font`, and anything those faces lack falls to the default path (the CJK file,
//! with no coverage check). So Thai, Devanagari, Arabic and the other scripts of the account
//! language picker are reachable only because a face named for them is in the library:
//!
//!   * `appfont.ttf`, `appfont-bold.ttf` - Inter. Bold also answers to the family **"PlxSubs"**
//!     (a name record under Windows langID 0x0407), which the synthesized subtitle style names.
//!   * `fonts/subs/NotoSans<Script>-Bold.ttf` - one per script, cut by `tools/cut-noto-subs.py`,
//!     listed in `fonts/subs/manifest.json`. Each answers to "PlxSubs" and "Inter" as well as to its
//!     own name, and carries no Latin, digit or punctuation codepoint Inter Bold has.
//!
//! **The order is load-bearing.** libass breaks a tie between equally good members of a family by
//! the order they were added, and takes the first member for code 0 without a coverage check, so
//! both Inter faces go in before every Noto face: Latin, digits and punctuation can never be drawn
//! by a Noto face. The Noto faces follow in manifest order.
//!
//! **Read at create.** The bundled set is read from disk each time a renderer is created, handed to
//! libass (`ass_add_font` copies the bytes) and dropped: its resident cost is libass's one copy per
//! live renderer. The one exception is the viewer's typeface pick ([`choice`]): read once per process
//! and lent to libass by reference (`plx_ass_add_font_borrowed`), so a ~13 MB system face is resident
//! once, and outlives every renderer that borrows it.

use super::Fault;
use crate::player::text_style::{FaceFiles, FontFace};
use plx_plex::plex::session::SubtitleFont;
use serde::Deserialize;
use spool_handoff::SubtitleFamily;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Inter Regular, then Inter Bold.
const INTER: [&str; 2] = ["appfont.ttf", "appfont-bold.ttf"];
/// Where the Noto faces and their manifest sit, under the app directory.
const SUBS_DIR: &str = "fonts/subs";
const MANIFEST: &str = "manifest.json";

#[derive(Deserialize)]
struct Manifest {
    faces: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    file: String,
}

/// Every bundled face, in the order the renderer adds it. A missing or unreadable manifest is
/// `FontsUnavailable`, like a missing Inter: a package without them is broken, and subtitles that
/// silently lose a script are worse than a subtitle error that says why.
pub(super) fn bundled(asset_dir: &Path) -> Result<Vec<PathBuf>, Fault> {
    let dir = asset_dir.join(SUBS_DIR);
    let manifest: Manifest = std::fs::read(dir.join(MANIFEST))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or(Fault::FontsUnavailable)?;
    if manifest.faces.is_empty() {
        return Err(Fault::FontsUnavailable);
    }
    let mut files: Vec<PathBuf> = INTER.iter().map(|name| asset_dir.join(name)).collect();
    for entry in manifest.faces {
        // A bare file name: the manifest is payload, but a path out of the directory is never right.
        let plain = !entry.file.is_empty()
            && entry.file.ends_with(".ttf")
            && !entry.file.contains(['/', '\\', '\0'])
            && !entry.file.starts_with('.');
        if !plain {
            return Err(Fault::FontsUnavailable);
        }
        files.push(dir.join(entry.file));
    }
    Ok(files)
}

/// The faces of the viewer's typeface pick that the bundled set does not hold: each with the name
/// libass is told (its file name) and its bytes, read ONCE per process and shared by every renderer
/// (`plx_ass_add_font_borrowed`), because the television's own LG Display file is ~13 MB. Inter and
/// any face that is missing or unreadable give nothing: the style's family then falls back to
/// "Inter" in libass, so a set without the file draws today's captions. A failed read is not
/// retried (the cache keeps the empty answer), so a missing system font costs one stat per process.
pub(crate) fn choice(asset_dir: &Path, font: SubtitleFont) -> Vec<(String, Arc<[u8]>)> {
    static CACHE: Mutex<Vec<(SubtitleFont, Vec<(String, Arc<[u8]>)>)>> = Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, faces)) = cache.iter().find(|(f, _)| *f == font) {
        return faces.clone();
    }
    let paths: Vec<PathBuf> = match FontFace::of(font).files {
        FaceFiles::Builtin => Vec::new(),
        FaceFiles::Bundled(files) => files.iter().map(|file| asset_dir.join(file)).collect(),
        FaceFiles::System(path) => vec![PathBuf::from(path)],
    };
    let mut faces = Vec::new();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        match std::fs::read(&path) {
            Ok(bytes) if !bytes.is_empty() && !name.is_empty() => faces.push((name, Arc::from(bytes))),
            _ => plx_base::eventlog::log(&format!("ass: subtitle font {font:?} has no readable face at {name}")),
        }
    }
    cache.push((font, faces.clone()));
    faces
}

/// A system face that has a usable TrueType font and the family name libass will request.
pub(crate) struct FamilyFace {
    pub family: &'static str,
    pub size_ratio: f64,
    pub coverage: plx_base::fontcov::Coverage,
    pub bytes: Arc<[u8]>,
}

fn family_face(family: &'static str, bytes: Vec<u8>) -> Option<FamilyFace> {
    use super::font_names::{be16, faces, fold, table};
    if bytes.get(..4)? != [0, 1, 0, 0] {
        return None;
    }
    let names = faces(&bytes)?;
    let expected = fold(family.as_bytes())?;
    if !names.first()?.families.contains(&expected) {
        return None;
    }
    for tag in [b"glyf", b"loca", b"hhea", b"hmtx", b"maxp"] {
        if table(&bytes, 0, tag)?.is_empty() {
            return None;
        }
    }
    let coverage = plx_base::fontcov::of_reader(&mut std::io::Cursor::new(&bytes)).ok()?;
    if !coverage.contains(u32::from('H')) {
        return None;
    }
    let head = table(&bytes, 0, b"head")?;
    let os2 = table(&bytes, 0, b"OS/2")?;
    let units = be16(head, 18)? as f64;
    let win = (be16(os2, 74)? + be16(os2, 76)?) as f64;
    if !(16.0..=16384.0).contains(&units) || win == 0.0 {
        return None;
    }
    let cap = be16(os2, 88).filter(|&cap| cap > 0).map(|cap| cap as f64)
        .unwrap_or(units * crate::player::text_style::INTER_CAP_EM);
    let size_ratio = win / cap;
    (0.5..=4.0).contains(&size_ratio).then(|| FamilyFace { family, size_ratio, coverage, bytes: bytes.into() })
}

fn read_family(path: &str, name: &'static str) -> Option<FamilyFace> {
    use std::io::Read;
    const MAX_BYTES: u64 = 2 * 1024 * 1024;
    let file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    family_face(name, bytes)
}

#[derive(Default)]
struct SystemFamilies {
    serif: Option<Arc<FamilyFace>>,
    monospace: Option<Arc<FamilyFace>>,
}

static SYSTEM_FAMILIES: OnceLock<SystemFamilies> = OnceLock::new();
static FAMILY_READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The settings and playback threads only consult the completed inventory.
pub(crate) fn warm_families() {
    use std::sync::atomic::Ordering;
    if FAMILY_READING.swap(true, Ordering::AcqRel) { return }
    if !plx_base::task::spawn_small("caption-fonts", || {
        SYSTEM_FAMILIES.get_or_init(|| SystemFamilies {
            serif: read_family("/usr/share/fonts/DroidSerif-Regular.ttf", "Droid Serif").map(Arc::new),
            monospace: read_family("/usr/share/fonts/DroidSansMono.ttf", "Droid Sans Mono").map(Arc::new),
        });
    }) {
        FAMILY_READING.store(false, Ordering::Release);
    }
}

pub(crate) fn family(family: SubtitleFamily) -> Option<Arc<FamilyFace>> {
    #[cfg(test)]
    if let Some(result) = FAMILY_FIXTURE.with(|slot| {
        let slot = slot.borrow();
        slot.as_ref().filter(|(pick, _)| *pick == family).map(|(_, face)| face.clone())
    }) {
        return result;
    }

    let faces = SYSTEM_FAMILIES.get()?;
    match family {
        SubtitleFamily::Serif => faces.serif.clone(),
        SubtitleFamily::Monospace => faces.monospace.clone(),
        SubtitleFamily::SansSerif => None,
    }
}

pub(super) fn emoji(asset_dir: &Path) -> Option<&'static (Arc<[u8]>, plx_base::fontcov::Coverage)> {
    static EMOJI: OnceLock<Option<(Arc<[u8]>, plx_base::fontcov::Coverage)>> = OnceLock::new();
    EMOJI.get_or_init(|| {
        let bytes = std::fs::read(asset_dir.join("appfont-emoji.ttf")).ok()?;
        let coverage = plx_base::fontcov::of_reader(&mut std::io::Cursor::new(&bytes)).ok()?;
        Some((bytes.into(), coverage))
    }).as_ref()
}

#[cfg(test)]
thread_local! {
    static FAMILY_FIXTURE: std::cell::RefCell<Option<(SubtitleFamily, Option<Arc<FamilyFace>>)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_family_fixture(pick: SubtitleFamily, face: Option<FamilyFace>, test: impl FnOnce()) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) { FAMILY_FIXTURE.with(|slot| slot.replace(None)); }
    }
    FAMILY_FIXTURE.with(|slot| slot.replace(Some((pick, face.map(Arc::new)))));
    let _reset = Reset;
    test();
}

#[cfg(test)]
mod tests;

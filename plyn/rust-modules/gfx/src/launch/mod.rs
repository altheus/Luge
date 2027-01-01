//! Launch scene and its fade over the live page. Requires the shell's current context throughout
//! construction, drawing and destruction. The caller owns presentation.
use crate::gl_boundary::gl_imports;
#[cfg(not(any(test, feature = "test-support")))]
use std::ffi::c_char;
use std::ffi::{c_void, CStr};
use std::marker::PhantomData;
use std::ptr;

mod atlas;
mod motion;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Vertex {
    pub xy: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

gl_imports! {
    fn glGetString(name: u32) -> *const c_char; std::ptr::null();
    fn glGetError() -> u32; 0;
    fn glGetIntegerv(name: u32, value: *mut i32); ();
    fn glGetFloatv(name: u32, value: *mut f32); ();
    fn glGetBooleanv(name: u32, value: *mut u8); ();
    fn glIsEnabled(cap: u32) -> u8; 0;
    fn glEnable(cap: u32); ();
    fn glDisable(cap: u32); ();
    fn glBlendFuncSeparate(sr: u32, dr: u32, sa: u32, da: u32); ();
    fn glBlendEquationSeparate(rgb: u32, alpha: u32); ();
    fn glColorMask(r: u8, g: u8, b: u8, a: u8); ();
    fn glViewport(x: i32, y: i32, w: i32, h: i32); ();
    fn glClearColor(r: f32, g: f32, b: f32, a: f32); ();
    fn glClear(mask: u32); ();
    fn glBindFramebuffer(target: u32, name: u32); ();
    fn glGenFramebuffers(n: i32, names: *mut u32); ();
    fn glFramebufferTexture2D(target: u32, point: u32, kind: u32, tex: u32, level: i32); ();
    fn glCheckFramebufferStatus(target: u32) -> u32; 0;
    fn glDeleteFramebuffers(n: i32, names: *const u32); ();
    fn glCreateShader(kind: u32) -> u32; 0;
    fn glShaderSource(shader: u32, n: i32, src: *const *const c_char, len: *const i32); ();
    fn glCompileShader(shader: u32); ();
    fn glGetShaderiv(shader: u32, key: u32, value: *mut i32); ();
    fn glDeleteShader(shader: u32); ();
    fn glCreateProgram() -> u32; 0;
    fn glAttachShader(program: u32, shader: u32); ();
    fn glBindAttribLocation(program: u32, index: u32, name: *const c_char); ();
    fn glLinkProgram(program: u32); ();
    fn glGetProgramiv(program: u32, key: u32, value: *mut i32); ();
    fn glDeleteProgram(program: u32); ();
    fn glUseProgram(program: u32); ();
    fn glGetUniformLocation(program: u32, name: *const c_char) -> i32; -1;
    fn glUniform2f(loc: i32, x: f32, y: f32); ();
    fn glGenTextures(n: i32, names: *mut u32); ();
    fn glActiveTexture(unit: u32); ();
    fn glBindTexture(target: u32, name: u32); ();
    fn glTexParameteri(target: u32, key: u32, value: i32); ();
    fn glPixelStorei(key: u32, value: i32); ();
    fn glTexImage2D(target: u32, level: i32, internal: i32, w: i32, h: i32,
        border: i32, format: u32, ty: u32, pixels: *const c_void); ();
    fn glDeleteTextures(n: i32, names: *const u32); ();
    fn glGenBuffers(n: i32, names: *mut u32); ();
    fn glBindBuffer(target: u32, name: u32); ();
    fn glBufferData(target: u32, size: isize, data: *const c_void, usage: u32); ();
    fn glDeleteBuffers(n: i32, names: *const u32); ();
    fn glGetVertexAttribiv(index: u32, key: u32, value: *mut i32); ();
    fn glGetVertexAttribPointerv(index: u32, key: u32, value: *mut *mut c_void); ();
    fn glVertexAttribPointer(index: u32, size: i32, ty: u32, normalized: u8,
        stride: i32, pointer: *const c_void); ();
    fn glEnableVertexAttribArray(index: u32); ();
    fn glDisableVertexAttribArray(index: u32); ();
    fn glDrawArrays(mode: u32, first: i32, count: i32); ();

    // Desktop core requires a VAO. GLES2 on the TV exports none of these.
    #[cfg(not(target_arch = "arm"))]
    fn glGenVertexArrays(n: i32, names: *mut u32); ();
    #[cfg(not(target_arch = "arm"))]
    fn glBindVertexArray(name: u32); ();
    #[cfg(not(target_arch = "arm"))]
    fn glDeleteVertexArrays(n: i32, names: *const u32); ();
}

const SIZE: (i32, i32) = (1600, 900);
const TEXTURE: u32 = 0x0DE1;
const ARRAY_BUFFER: u32 = 0x8892;
const BLEND: u32 = 0x0BE2;
// Keep dithering off for both passes from the first draw. Main UI setup
// disables it too. Switching it mid-loop can rebuild both driver programs.
const DITHER: u32 = 0x0BD0;
const CAPS: [u32; 8] = [BLEND, 0x0C11, 0x0B71, 0x0B90, 0x0B44, 0x809E, 0x80A0, DITHER];

/// Only scalar integer queries belong here.
unsafe fn scalar(key: u32) -> i32 {
    let mut value = 0;
    glGetIntegerv(key, &mut value);
    value
}

unsafe fn attach(program: u32, kind: u32, prefix: &CStr, source: &CStr) -> bool {
    let shader = glCreateShader(kind);
    if shader == 0 {
        return false;
    }
    let parts = [prefix.as_ptr(), source.as_ptr()];
    glShaderSource(shader, 2, parts.as_ptr(), ptr::null());
    glCompileShader(shader);
    let mut ok = 0;
    glGetShaderiv(shader, 0x8B81, &mut ok); // COMPILE_STATUS
    if ok != 0 {
        glAttachShader(program, shader);
    }
    glDeleteShader(shader);
    ok != 0
}

unsafe fn link(slot: &mut u32, es: bool) -> Option<i32> {
    let (vs, fs) = if es {
        (c"", c"precision mediump float;\n")
    } else {
        (c"#version 410 core\n#define attribute in\n#define varying out\n",
         c"#version 410 core\n#define varying in\n#define texture2D texture\nout vec4 result;\n#define gl_FragColor result\n")
    };
    let vertex = c"
        attribute vec4 position_uv;
        attribute vec4 tint;
        uniform vec2 scale;
        varying mediump vec2 uv;
        varying mediump vec4 color;
        void main() {
            gl_Position = vec4((position_uv.xy - vec2(800.,450.)) * scale, 0., 1.);
            uv = position_uv.zw;
            color = tint;
        }";
    let fragment = c"
        uniform sampler2D sprites;
        varying mediump vec2 uv;
        varying mediump vec4 color;
        void main() {
            gl_FragColor = texture2D(sprites, uv) * color;
        }";
    let parts = [c"0:position_uv,1:tint", vs, vertex, fs, fragment];
    let program = *slot;
    if let Some(p) = crate::programs::restore(&parts) {
        let scale = glGetUniformLocation(p, c"scale".as_ptr());
        if scale >= 0 {
            glDeleteProgram(program);
            *slot = p;
            return Some(scale);
        }
        glDeleteProgram(p);
    }
    if !attach(program, 0x8B31, vs, vertex) || !attach(program, 0x8B30, fs, fragment) {
        return None;
    }
    glBindAttribLocation(program, 0, c"position_uv".as_ptr());
    glBindAttribLocation(program, 1, c"tint".as_ptr());
    crate::programs::hint(program);
    glLinkProgram(program);
    let mut ok = 0;
    glGetProgramiv(program, 0x8B82, &mut ok); // LINK_STATUS
    if ok == 0 {
        return None;
    }
    crate::programs::remember(&parts, program);
    // A freshly linked sampler defaults to texture unit zero.
    let scale = glGetUniformLocation(program, c"scale".as_ptr());
    (scale >= 0).then_some(scale)
}

// On GLES2 a pointer captures the buffer bound when it was specified, even
// for disabled attributes. Restore that buffer before replaying each pointer.
struct Attribute {
    fields: [i32; 6],
    pointer: *mut c_void,
}

impl Attribute {
    unsafe fn save(index: u32) -> Self {
        let mut pointer = ptr::null_mut();
        glGetVertexAttribPointerv(index, 0x8645, &mut pointer);
        let fields = [0x889F, 0x8623, 0x8625, 0x886A, 0x8624, 0x8622].map(|key| {
            let mut value = 0;
            glGetVertexAttribiv(index, key, &mut value);
            value
        });
        Self { fields, pointer }
    }

    unsafe fn restore(self, index: u32) {
        let [buffer, size, ty, normalized, stride, enabled] = self.fields;
        glBindBuffer(ARRAY_BUFFER, buffer as u32);
        glVertexAttribPointer(index, size, ty as u32, normalized as u8, stride, self.pointer);
        if enabled == 0 {
            glDisableVertexAttribArray(index);
        }
    }
}

/// Keep all names local to this context and its owner thread.
pub struct Renderer {
    program: u32,
    texture: u32,
    scene: u32,
    target: u32,
    buffer: u32,
    #[cfg(not(target_arch = "arm"))]
    vao: u32,
    es: bool,
    scale: i32,
    vertices: Vec<Vertex>,
    _thread: PhantomData<*mut ()>,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            #[cfg(not(target_arch = "arm"))]
            if self.vao != 0 {
                glDeleteVertexArrays(1, &self.vao);
            }
            glDeleteBuffers(1, &self.buffer);
            glDeleteFramebuffers(1, &self.target);
            glDeleteTextures(1, &self.scene);
            glDeleteTextures(1, &self.texture);
            if self.program != 0 {
                glDeleteProgram(self.program);
            }
        }
    }
}

// Shared context. Only errors from this pass should disable launch.
// Bound the drain and fail closed on memory loss or a lost context.
unsafe fn begin_pass() -> bool {
    for _ in 0..8 {
        match glGetError() {
            0 => return true,
            0x0505 | 0x0507 => return false,
            _ => {}
        }
    }
    false
}

impl Renderer {
    /// Called once after context creation. Any failure skips the animation.
    pub fn new() -> Option<Self> {
        unsafe {
            if !begin_pass() {
                return None;
            }
            let version = glGetString(0x1F02);
            if version.is_null() {
                return None;
            }
            let version = CStr::from_ptr(version).to_bytes();
            let es = version.starts_with(b"OpenGL ES");
            if cfg!(target_arch = "arm") && !es {
                return None;
            }
            let limit = scalar(0x0D33); // MAX_TEXTURE_SIZE
            if limit < SIZE.0 || atlas::WIDTH.max(atlas::HEIGHT) > limit as usize {
                return None;
            }
            let mut renderer = Self {
                program: glCreateProgram(),
                texture: 0,
                scene: 0,
                target: 0,
                buffer: 0,
                #[cfg(not(target_arch = "arm"))]
                vao: 0,
                es,
                scale: -1,
                vertices: Vec::with_capacity(motion::capacity() + 6),
                _thread: PhantomData,
            };
            if renderer.program == 0 {
                return None;
            }
            renderer.scale = link(&mut renderer.program, es)?;
            #[cfg(not(target_arch = "arm"))]
            if !es {
                glGenVertexArrays(1, &mut renderer.vao);
                if renderer.vao == 0 {
                    return None;
                }
            }
            glGenBuffers(1, &mut renderer.buffer);
            glGenTextures(1, &mut renderer.texture);
            glGenTextures(1, &mut renderer.scene);
            glGenFramebuffers(1, &mut renderer.target);
            if renderer.buffer == 0 || renderer.texture == 0 || renderer.scene == 0 || renderer.target == 0 {
                return None;
            }
            let pixels = atlas::pixels()?;
            if pixels.len() != atlas::WIDTH.checked_mul(atlas::HEIGHT)?.checked_mul(4)? {
                return None;
            }
            let texture = scalar(0x8069); // TEXTURE_BINDING_2D on the current unit
            let alignment = scalar(0x0CF5);
            // An inherited row length or skip could read beyond the decoded slice.
            // These settings and pixel unpack buffers are absent in GLES2.
            let layout = [0x0CF2, 0x0CF3, 0x0CF4];
            let unpack = (!es || version.starts_with(b"OpenGL ES 3")).then(|| {
                let buffer = scalar(0x88EF);
                glBindBuffer(0x88EC, 0);
                let values = layout.map(|key| {
                    let value = scalar(key);
                    glPixelStorei(key, 0);
                    value
                });
                (buffer, values)
            });
            glPixelStorei(0x0CF5, 1);
            for (name, w, h, data) in [
                (renderer.texture, atlas::WIDTH as i32, atlas::HEIGHT as i32, pixels.as_ptr().cast()),
                (renderer.scene, SIZE.0, SIZE.1, ptr::null::<c_void>()),
            ] {
                glBindTexture(TEXTURE, name);
                for key in [0x2800, 0x2801] {
                    glTexParameteri(TEXTURE, key, 0x2601); // LINEAR, no mipmaps
                }
                for key in [0x2802, 0x2803] {
                    glTexParameteri(TEXTURE, key, 0x812F); // CLAMP_TO_EDGE for NPOT
                }
                glTexImage2D(TEXTURE, 0, 0x1908, w, h, 0, 0x1908, 0x1401, data);
            }
            let target = if es { 0x8D40 } else { 0x8CA9 };
            let framebuffer = scalar(0x8CA6);
            glBindFramebuffer(target, renderer.target);
            glFramebufferTexture2D(target, 0x8CE0, TEXTURE, renderer.scene, 0);
            let complete = glCheckFramebufferStatus(target) == 0x8CD5;
            glBindFramebuffer(target, framebuffer as u32);
            glBindTexture(TEXTURE, texture as u32);
            glPixelStorei(0x0CF5, alignment);
            if let Some((buffer, values)) = unpack {
                for (key, value) in layout.into_iter().zip(values) {
                    glPixelStorei(key, value);
                }
                glBindBuffer(0x88EC, buffer as u32);
            }
            (glGetError() == 0 && complete).then_some(renderer)
        }
    }

    /// Composite the entire scene once, including its backdrop. Fading its
    /// shapes one by one would let the page bleed through where they overlap.
    /// `exit` is when the mark leaves, infinite while there is no page to reveal.
    pub fn draw(&mut self, ms: f32, exit: f32, opacity: f32, brand: f32, width: i32, height: i32) -> bool {
        if width <= 0 || height <= 0 || !ms.is_finite() || exit.is_nan() || !(0.0..=1.0).contains(&opacity) {
            return false;
        }
        self.vertices.clear();
        motion::scene(ms.max(0.), exit, brand, &mut self.vertices);
        let count = self.vertices.len() as i32;
        // The FBO origin is bottom left. Preserve the aspect ratio and
        // centre the art on surfaces that differ from the design viewport.
        let (w, h) = (width as f32, height as f32);
        let scale = (w / SIZE.0 as f32).min(h / SIZE.1 as f32);
        for [u, v] in [[0., 0.], [1., 0.], [1., 1.], [0., 0.], [1., 1.], [0., 1.]] {
            let uv = [0.5 + (u - 0.5) * w / (scale * SIZE.0 as f32),
                      0.5 - (v - 0.5) * h / (scale * SIZE.1 as f32)];
            self.vertices.push(Vertex { xy: [u * SIZE.0 as f32, v * SIZE.1 as f32], uv,
                color: [1., 1., 1., opacity] });
        }
        unsafe {
            if !begin_pass() {
                return false;
            }
            let buffer = scalar(0x8894); // ARRAY_BUFFER_BINDING
            if !self.vertices.is_empty() {
                glBindBuffer(ARRAY_BUFFER, self.buffer);
                glBufferData(ARRAY_BUFFER, std::mem::size_of_val(self.vertices.as_slice()) as isize,
                    self.vertices.as_ptr().cast(), 0x88E0); // STREAM_DRAW
                // A failed allocation may leave the previous, shorter store.
                if glGetError() != 0 {
                    glBindBuffer(ARRAY_BUFFER, buffer as u32);
                    return false;
                }
            }

            let program = scalar(0x8B8D);
            let framebuffer = scalar(0x8CA6);
            let target = if self.es { 0x8D40 } else { 0x8CA9 }; // FRAMEBUFFER / DRAW_FRAMEBUFFER
            let unit = scalar(0x84E0);
            glActiveTexture(0x84C0);
            let texture = scalar(0x8069);
            let mut viewport = [0; 4];
            let mut clear = [0.; 4];
            let mut mask = [0; 4];
            glGetIntegerv(0x0BA2, viewport.as_mut_ptr());
            glGetFloatv(0x0C22, clear.as_mut_ptr());
            glGetBooleanv(0x0C23, mask.as_mut_ptr());
            let enabled = CAPS.map(|cap| glIsEnabled(cap) != 0);
            let [sr, dr, sa, da, rgb, alpha] =
                [0x80C9, 0x80C8, 0x80CB, 0x80CA, 0x8009, 0x883D].map(|key| scalar(key) as u32);

            glBindFramebuffer(target, self.target);
            glViewport(0, 0, SIZE.0, SIZE.1);
            for cap in &CAPS[1..] { glDisable(*cap); }
            glColorMask(1, 1, 1, 1);
            glClearColor(3. / 255., 4. / 255., 6. / 255., 1.);
            glClear(0x4000);
            glEnable(BLEND);
            glBlendEquationSeparate(0x8006, 0x8006);
            glBlendFuncSeparate(0x0302, 0x0303, 1, 0x0303);
            glUseProgram(self.program);
            glBindTexture(TEXTURE, self.texture);
            glUniform2f(self.scale, 2. / SIZE.0 as f32, -2. / SIZE.1 as f32);
            self.triangles(0, count);

            // Never clear the real frame. Its page and posters have already drawn.
            glBindFramebuffer(target, plx_base::surface::frame_fb());
            glViewport(0, 0, width, height);
            glBindTexture(TEXTURE, self.scene);
            self.triangles(count, 6);

            glBindBuffer(ARRAY_BUFFER, buffer as u32);
            glBindTexture(TEXTURE, texture as u32);
            glActiveTexture(unit as u32);
            glUseProgram(program as u32);
            glBlendFuncSeparate(sr, dr, sa, da);
            glBlendEquationSeparate(rgb, alpha);
            for (cap, on) in CAPS.into_iter().zip(enabled) {
                if on { glEnable(cap); } else { glDisable(cap); }
            }
            glClearColor(clear[0], clear[1], clear[2], clear[3]);
            glColorMask(mask[0], mask[1], mask[2], mask[3]);
            glViewport(viewport[0], viewport[1], viewport[2], viewport[3]);
            glBindFramebuffer(target, framebuffer as u32);
            glGetError() == 0
        }
    }

    unsafe fn triangles(&self, first: i32, count: i32) {
        #[cfg(not(target_arch = "arm"))]
        let previous = if !self.es {
            let name = scalar(0x85B5);
            glBindVertexArray(self.vao);
            Some(name)
        } else {
            None
        };
        let saved = self.es.then(|| [0, 1].map(|i| Attribute::save(i)));
        // On GLES each restored attribute rebinds its own buffer, which may
        // be zero. Every pass must capture our VBO before supplying offsets.
        glBindBuffer(ARRAY_BUFFER, self.buffer);
        let stride = std::mem::size_of::<Vertex>() as i32;
        for (index, offset) in [(0, 0), (1, std::mem::offset_of!(Vertex, color))] {
            glEnableVertexAttribArray(index);
            glVertexAttribPointer(index, 4, 0x1406, 0, stride, offset as *const c_void);
        }
        glDrawArrays(4, first, count);
        if let Some([position_uv, tint]) = saved {
            position_uv.restore(0);
            tint.restore(1);
        }
        #[cfg(not(target_arch = "arm"))]
        if let Some(name) = previous {
            glBindVertexArray(name as u32);
        }
    }
}

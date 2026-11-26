//! OpenGL renderer (via glow) used inside a `GtkGLArea`.

use std::collections::HashMap;
use std::io::{BufReader, Cursor};

use glam::{Mat4, Vec3};
use glow::HasContext;
use shakmaty::{Color, Role, Square};

use crate::scene::{self, Highlight, Mark, Scene, BOARD_Y};

// ---------------------------------------------------------------- loading GL

pub fn load_gl() -> glow::Context {
    #[cfg(target_os = "macos")]
    unsafe {
        use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_LAZY};
        let lib = Library::open(
            Some("/System/Library/Frameworks/OpenGL.framework/OpenGL"),
            RTLD_LAZY | RTLD_GLOBAL,
        )
        .expect("OpenGL framework");
        let gl = glow::Context::from_loader_function(|name| {
            lib.get::<*const std::ffi::c_void>(name.as_bytes())
                .map(|s| *s)
                .unwrap_or(std::ptr::null())
        });
        std::mem::forget(lib);
        gl
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    unsafe {
        use libloading::Library;
        type GetProc = unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;
        let egl = Library::new("libEGL.so.1").ok();
        let glx = Library::new("libGL.so.1").ok();
        let gles = Library::new("libGLESv2.so.2").ok();
        let egl_get: Option<GetProc> = egl.as_ref().and_then(|l| l.get::<GetProc>(b"eglGetProcAddress").ok().map(|s| *s));
        let glx_get: Option<GetProc> = glx.as_ref().and_then(|l| l.get::<GetProc>(b"glXGetProcAddressARB").ok().map(|s| *s));
        let gl = glow::Context::from_loader_function_cstr(|name| {
            for lib in [&glx, &gles].into_iter().flatten() {
                if let Ok(s) = lib.get::<*const std::ffi::c_void>(name.to_bytes()) {
                    if !s.is_null() {
                        return *s;
                    }
                }
            }
            if let Some(f) = egl_get {
                let p = f(name.as_ptr());
                if !p.is_null() {
                    return p;
                }
            }
            if let Some(f) = glx_get {
                return f(name.as_ptr());
            }
            std::ptr::null()
        });
        std::mem::forget((egl, glx, gles));
        gl
    }
    #[cfg(windows)]
    unsafe {
        use libloading::Library;
        type GetProc = unsafe extern "system" fn(*const std::ffi::c_char) -> *const std::ffi::c_void;
        let lib = Library::new("opengl32.dll").expect("opengl32.dll");
        let wgl: GetProc = *lib.get::<GetProc>(b"wglGetProcAddress").unwrap();
        let gl = glow::Context::from_loader_function_cstr(|name| {
            let p = wgl(name.as_ptr());
            if !p.is_null() && p as isize > 3 && p as isize != -1 {
                return p;
            }
            lib.get::<*const std::ffi::c_void>(name.to_bytes()).map(|s| *s).unwrap_or(std::ptr::null())
        });
        std::mem::forget(lib);
        gl
    }
}

// ---------------------------------------------------------------- assets

const BOARD_OBJ: &[u8] = include_bytes!("../assets/board.obj");
const BOARD_PNG: &[u8] = include_bytes!("../assets/board.png");
const PIECES_PNG: &[u8] = include_bytes!("../assets/pieces.png");

fn piece_obj(color: Color, role: Role) -> &'static [u8] {
    match (color, role) {
        (Color::White, Role::Pawn) => include_bytes!("../assets/W_Pawn.obj"),
        (Color::White, Role::Knight) => include_bytes!("../assets/W_Knight.obj"),
        (Color::White, Role::Bishop) => include_bytes!("../assets/W_Bishop.obj"),
        (Color::White, Role::Rook) => include_bytes!("../assets/W_Rook.obj"),
        (Color::White, Role::Queen) => include_bytes!("../assets/W_Queen.obj"),
        (Color::White, Role::King) => include_bytes!("../assets/W_King.obj"),
        (Color::Black, Role::Pawn) => include_bytes!("../assets/B_Pawn.obj"),
        (Color::Black, Role::Knight) => include_bytes!("../assets/B_Knight.obj"),
        (Color::Black, Role::Bishop) => include_bytes!("../assets/B_Bishop.obj"),
        (Color::Black, Role::Rook) => include_bytes!("../assets/B_Rook.obj"),
        (Color::Black, Role::Queen) => include_bytes!("../assets/B_Queen.obj"),
        (Color::Black, Role::King) => include_bytes!("../assets/B_King.obj"),
    }
}

fn parse_obj(bytes: &[u8]) -> (Vec<f32>, Vec<u32>) {
    let mut reader = BufReader::new(Cursor::new(bytes));
    let opts = tobj::LoadOptions { single_index: true, triangulate: true, ..Default::default() };
    let (models, _) = tobj::load_obj_buf(&mut reader, &opts, |_| Err(tobj::LoadError::OpenFileFailed))
        .expect("valid OBJ");
    let mut verts = Vec::new();
    let mut idx = Vec::new();
    for m in models {
        let mesh = m.mesh;
        let base = (verts.len() / 8) as u32;
        let n = mesh.positions.len() / 3;
        for i in 0..n {
            verts.extend_from_slice(&mesh.positions[i * 3..i * 3 + 3]);
            if mesh.normals.len() >= (i + 1) * 3 {
                verts.extend_from_slice(&mesh.normals[i * 3..i * 3 + 3]);
            } else {
                verts.extend_from_slice(&[0.0, 1.0, 0.0]);
            }
            if mesh.texcoords.len() >= (i + 1) * 2 {
                verts.push(mesh.texcoords[i * 2]);
                verts.push(1.0 - mesh.texcoords[i * 2 + 1]);
            } else {
                verts.extend_from_slice(&[0.0, 0.0]);
            }
        }
        idx.extend(mesh.indices.iter().map(|i| i + base));
    }
    (verts, idx)
}

// ---------------------------------------------------------------- shaders

const SCENE_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_nrm;
layout(location = 2) in vec2 a_uv;
uniform mat4 u_model;
uniform mat4 u_vp;
uniform mat4 u_light_vp;
out vec3 v_wpos;
out vec3 v_nrm;
out vec2 v_uv;
out vec4 v_lpos;
void main() {
    vec4 w = u_model * vec4(a_pos, 1.0);
    v_wpos = w.xyz;
    v_nrm = mat3(u_model) * a_nrm;
    v_uv = a_uv;
    v_lpos = u_light_vp * w;
    gl_Position = u_vp * w;
}
"#;

const SCENE_FS: &str = r#"
in vec3 v_wpos;
in vec3 v_nrm;
in vec2 v_uv;
in vec4 v_lpos;
uniform sampler2D u_tex;
uniform sampler2D u_shadow;
uniform vec3 u_eye;
uniform vec3 u_light_dir;
uniform float u_alpha;
uniform vec4 u_tint;
uniform float u_spec;
uniform float u_shine;
uniform float u_exposure;
out vec4 frag;

float shadow_at(vec3 n) {
    vec3 p = v_lpos.xyz / v_lpos.w * 0.5 + 0.5;
    if (p.z > 1.0 || p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0) return 1.0;
    float bias = max(0.0012 * (1.0 - dot(n, u_light_dir)), 0.00035);
    vec2 texel = 1.0 / vec2(textureSize(u_shadow, 0));
    float s = 0.0;
    for (int x = -2; x <= 2; x++) {
        for (int y = -2; y <= 2; y++) {
            float d = texture(u_shadow, p.xy + vec2(float(x), float(y)) * texel * 1.25).r;
            s += (p.z - bias > d) ? 0.0 : 1.0;
        }
    }
    return s / 25.0;
}

vec3 aces(vec3 x) {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
}

void main() {
    vec3 albedo = pow(texture(u_tex, v_uv).rgb, vec3(2.2));
    vec3 n = normalize(v_nrm);
    if (!gl_FrontFacing) n = -n;
    vec3 v = normalize(u_eye - v_wpos);
    vec3 l = normalize(u_light_dir);
    vec3 h = normalize(l + v);
    float sh = shadow_at(n);

    float diff = max(dot(n, l), 0.0);
    float spec = pow(max(dot(n, h), 0.0), u_shine) * u_spec;

    vec3 l2 = normalize(vec3(0.55, 0.45, -0.6));
    float fill = max(dot(n, l2), 0.0) * 0.28;

    vec3 sky = vec3(0.55, 0.58, 0.65);
    vec3 ground = vec3(0.20, 0.16, 0.13);
    vec3 amb = mix(ground, sky, n.y * 0.5 + 0.5) * 0.55;

    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0) * 0.18;

    vec3 sun = vec3(1.0, 0.95, 0.86) * 2.1;
    vec3 col = albedo * (amb + diff * sh * sun + fill * vec3(0.8, 0.85, 1.0))
             + spec * sh * sun * 0.6 + rim * vec3(0.9, 0.92, 1.0) * (0.4 + 0.6 * sh);
    col = mix(col, u_tint.rgb, u_tint.a);
    col = aces(col * u_exposure);
    col = pow(col, vec3(1.0 / 2.2));
    frag = vec4(col, u_alpha);
}
"#;

const SHADOW_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
uniform mat4 u_model;
uniform mat4 u_light_vp;
void main() { gl_Position = u_light_vp * u_model * vec4(a_pos, 1.0); }
"#;

const SHADOW_FS: &str = r#"
out vec4 frag;
void main() { frag = vec4(1.0); }
"#;

const BG_VS: &str = r#"
out vec2 v_uv;
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const BG_FS: &str = r#"
in vec2 v_uv;
uniform vec3 u_top;
uniform vec3 u_bottom;
uniform vec2 u_res;
out vec4 frag;
void main() {
    vec3 c = mix(u_bottom, u_top, smoothstep(0.0, 1.0, v_uv.y));
    vec2 q = (v_uv - vec2(0.5, 0.55)) * vec2(u_res.x / u_res.y, 1.0);
    float vig = 1.0 - 0.35 * smoothstep(0.25, 1.1, length(q));
    c *= vig;
    // dithering to avoid banding
    float n = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453);
    c += (n - 0.5) / 255.0;
    frag = vec4(c, 1.0);
}
"#;

const OVERLAY_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_col;
layout(location = 3) in float a_mode;
uniform mat4 u_vp;
out vec2 v_uv;
out vec4 v_col;
out float v_mode;
void main() {
    v_uv = a_uv;
    v_col = a_col;
    v_mode = a_mode;
    gl_Position = u_vp * vec4(a_pos, 1.0);
}
"#;

const OVERLAY_FS: &str = r#"
in vec2 v_uv;
in vec4 v_col;
in float v_mode;
out vec4 frag;
float sd_round_box(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
void main() {
    vec2 p = v_uv;
    float a;
    if (v_mode < 0.5) {
        float d = sd_round_box(p, vec2(0.94), 0.22);
        a = 1.0 - smoothstep(-0.03, 0.03, d);
    } else if (v_mode < 1.5) {
        // crisp rounded outline with a faint tint inside
        float d = sd_round_box(p, vec2(0.90), 0.14);
        float fw = fwidth(d) * 1.2;
        float border = smoothstep(-0.085 - fw, -0.085, d) * (1.0 - smoothstep(-fw, 0.0, d));
        float inside = 1.0 - smoothstep(-fw, 0.0, d);
        a = max(border, inside * 0.12);
    } else if (v_mode < 3.5) {
        float r = length(p);
        a = pow(max(1.0 - r, 0.0), 1.6);
    } else {
        a = 1.0;
    }
    frag = vec4(v_col.rgb, v_col.a * a);
}
"#;

// ---------------------------------------------------------------- GPU objects

struct Mesh {
    vao: glow::VertexArray,
    count: i32,
}

struct Msaa {
    fbo: glow::Framebuffer,
    color: glow::Renderbuffer,
    depth: glow::Renderbuffer,
    w: i32,
    h: i32,
}

pub struct FrameParams<'a> {
    pub width: i32,
    pub height: i32,
    pub scene: &'a Scene,
    pub highlights: &'a [Highlight],
    pub arrows: &'a [(Square, Square, [f32; 4])],
    pub dark: bool,
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
    pub accent: [f32; 3],
    pub time: f32,
}

pub struct Renderer {
    gl: glow::Context,
    scene_prog: glow::Program,
    shadow_prog: glow::Program,
    bg_prog: glow::Program,
    overlay_prog: glow::Program,
    board: Mesh,
    pieces: HashMap<(Color, Role), Mesh>,
    board_tex: glow::Texture,
    pieces_tex: glow::Texture,
    shadow_fbo: glow::Framebuffer,
    shadow_tex: glow::Texture,
    empty_vao: glow::VertexArray,
    overlay_vao: glow::VertexArray,
    overlay_vbo: glow::Buffer,
    msaa: Option<Msaa>,
    samples: i32,
    header: String,
    uniforms: HashMap<(u32, &'static str), Option<glow::UniformLocation>>,
}

const SHADOW_SIZE: i32 = 2048;

impl Renderer {
    pub fn new(gl: glow::Context) -> Result<Renderer, String> {
        unsafe {
            let v = gl.version();
            let header = if v.is_embedded {
                "#version 300 es\nprecision highp float;\nprecision highp sampler2D;\n".to_string()
            } else {
                "#version 330 core\n".to_string()
            };
            let scene_prog = program(&gl, &header, SCENE_VS, SCENE_FS)?;
            let shadow_prog = program(&gl, &header, SHADOW_VS, SHADOW_FS)?;
            let bg_prog = program(&gl, &header, BG_VS, BG_FS)?;
            let overlay_prog = program(&gl, &header, OVERLAY_VS, OVERLAY_FS)?;

            let (bv, bi) = parse_obj(BOARD_OBJ);
            let board = upload_mesh(&gl, &bv, &bi)?;
            let mut pieces = HashMap::new();
            for color in [Color::White, Color::Black] {
                for role in [Role::Pawn, Role::Knight, Role::Bishop, Role::Rook, Role::Queen, Role::King] {
                    let (v, i) = parse_obj(piece_obj(color, role));
                    pieces.insert((color, role), upload_mesh(&gl, &v, &i)?);
                }
            }
            let board_tex = upload_texture(&gl, BOARD_PNG, true)?;
            let pieces_tex = upload_texture(&gl, PIECES_PNG, false)?;

            // shadow map
            let shadow_tex = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(shadow_tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::DEPTH_COMPONENT24 as i32,
                SHADOW_SIZE,
                SHADOW_SIZE,
                0,
                glow::DEPTH_COMPONENT,
                glow::UNSIGNED_INT,
                glow::PixelUnpackData::Slice(None),
            );
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let shadow_fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(shadow_fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::DEPTH_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(shadow_tex),
                0,
            );
            gl.draw_buffers(&[glow::NONE]);
            gl.read_buffer(glow::NONE);

            let empty_vao = gl.create_vertex_array()?;
            let overlay_vao = gl.create_vertex_array()?;
            let overlay_vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(overlay_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(overlay_vbo));
            let stride = 10 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, stride, 20);
            gl.enable_vertex_attrib_array(3);
            gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, stride, 36);
            gl.bind_vertex_array(None);

            let max_samples = gl.get_parameter_i32(glow::MAX_SAMPLES);
            let samples = max_samples.clamp(0, 4);

            Ok(Renderer {
                gl,
                scene_prog,
                shadow_prog,
                bg_prog,
                overlay_prog,
                board,
                pieces,
                board_tex,
                pieces_tex,
                shadow_fbo,
                shadow_tex,
                empty_vao,
                overlay_vao,
                overlay_vbo,
                msaa: None,
                samples,
                header,
                uniforms: HashMap::new(),
            })
        }
    }

    fn loc(&mut self, prog: glow::Program, name: &'static str) -> Option<glow::UniformLocation> {
        let key = (prog.0.get(), name);
        if let Some(l) = self.uniforms.get(&key) {
            return l.clone();
        }
        let l = unsafe { self.gl.get_uniform_location(prog, name) };
        self.uniforms.insert(key, l.clone());
        l
    }

    fn set_mat4(&mut self, prog: glow::Program, name: &'static str, m: &Mat4) {
        let l = self.loc(prog, name);
        unsafe { self.gl.uniform_matrix_4_f32_slice(l.as_ref(), false, &m.to_cols_array()) };
    }
    fn set_vec3(&mut self, prog: glow::Program, name: &'static str, v: [f32; 3]) {
        let l = self.loc(prog, name);
        unsafe { self.gl.uniform_3_f32(l.as_ref(), v[0], v[1], v[2]) };
    }
    fn set_vec4(&mut self, prog: glow::Program, name: &'static str, v: [f32; 4]) {
        let l = self.loc(prog, name);
        unsafe { self.gl.uniform_4_f32(l.as_ref(), v[0], v[1], v[2], v[3]) };
    }
    fn set_f32(&mut self, prog: glow::Program, name: &'static str, v: f32) {
        let l = self.loc(prog, name);
        unsafe { self.gl.uniform_1_f32(l.as_ref(), v) };
    }
    fn set_i32(&mut self, prog: glow::Program, name: &'static str, v: i32) {
        let l = self.loc(prog, name);
        unsafe { self.gl.uniform_1_i32(l.as_ref(), v) };
    }

    fn ensure_msaa(&mut self, w: i32, h: i32) {
        if self.samples < 2 {
            return;
        }
        if let Some(m) = &self.msaa {
            if m.w == w && m.h == h {
                return;
            }
        }
        unsafe {
            if let Some(m) = self.msaa.take() {
                self.gl.delete_framebuffer(m.fbo);
                self.gl.delete_renderbuffer(m.color);
                self.gl.delete_renderbuffer(m.depth);
            }
            let gl = &self.gl;
            let fbo = gl.create_framebuffer().unwrap();
            let color = gl.create_renderbuffer().unwrap();
            let depth = gl.create_renderbuffer().unwrap();
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, self.samples, glow::RGBA8, w, h);
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, self.samples, glow::DEPTH_COMPONENT24, w, h);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::RENDERBUFFER, Some(depth));
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(fbo);
                gl.delete_renderbuffer(color);
                gl.delete_renderbuffer(depth);
                self.samples = 0;
                return;
            }
            self.msaa = Some(Msaa { fbo, color, depth, w, h });
        }
    }

    pub fn light_dir() -> Vec3 {
        Vec3::new(-0.45, 1.0, 0.55).normalize()
    }

    fn light_vp() -> Mat4 {
        let dir = Self::light_dir();
        let eye = dir * 1.0;
        let view = scene::look_at(eye, Vec3::ZERO, Vec3::Y);
        let proj = scene::ortho(-0.36, 0.36, -0.36, 0.36, 0.3, 1.8);
        proj * view
    }

    pub fn render(&mut self, p: &FrameParams) {
        let _ = &self.header;
        unsafe {
            let target_fbo_raw = self.gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING) as u32;
            let target_fbo = std::num::NonZeroU32::new(target_fbo_raw).map(glow::NativeFramebuffer);

            let w = p.width.max(1);
            let h = p.height.max(1);
            let aspect = w as f32 / h as f32;
            let view = p.scene.camera.view();
            let proj = p.scene.camera.proj(aspect);
            let vp = proj * view;
            let light_vp = Self::light_vp();

            // ---------- shadow pass
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.shadow_fbo));
            self.gl.viewport(0, 0, SHADOW_SIZE, SHADOW_SIZE);
            self.gl.enable(glow::DEPTH_TEST);
            self.gl.depth_mask(true);
            self.gl.disable(glow::BLEND);
            self.gl.clear(glow::DEPTH_BUFFER_BIT);
            self.gl.enable(glow::POLYGON_OFFSET_FILL);
            self.gl.polygon_offset(1.5, 3.0);
            let sp = self.shadow_prog;
            self.gl.use_program(Some(sp));
            self.set_mat4(sp, "u_light_vp", &light_vp);
            for vpiece in &p.scene.pieces {
                if vpiece.alpha < 0.35 || vpiece.scale < 0.05 {
                    continue;
                }
                let m = vpiece.model_matrix();
                self.set_mat4(sp, "u_model", &m);
                let mesh = &self.pieces[&(vpiece.piece.color, vpiece.piece.role)];
                self.gl.bind_vertex_array(Some(mesh.vao));
                self.gl.draw_elements(glow::TRIANGLES, mesh.count, glow::UNSIGNED_INT, 0);
            }
            self.gl.disable(glow::POLYGON_OFFSET_FILL);

            // ---------- main pass
            self.ensure_msaa(w, h);
            let main_fbo = self.msaa.as_ref().map(|m| m.fbo).or(target_fbo);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, main_fbo);
            self.gl.viewport(0, 0, w, h);
            self.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            // background
            self.gl.disable(glow::DEPTH_TEST);
            let bg = self.bg_prog;
            self.gl.use_program(Some(bg));
            let (top, bottom) = if p.dark {
                ([0.19, 0.19, 0.21], [0.075, 0.075, 0.085])
            } else {
                ([0.93, 0.93, 0.94], [0.74, 0.74, 0.77])
            };
            self.set_vec3(bg, "u_top", top);
            self.set_vec3(bg, "u_bottom", bottom);
            let l = self.loc(bg, "u_res");
            self.gl.uniform_2_f32(l.as_ref(), w as f32, h as f32);
            self.gl.bind_vertex_array(Some(self.empty_vao));
            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);

            // soft drop shadow under the board
            self.gl.enable(glow::BLEND);
            self.gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            let mut ov: Vec<f32> = Vec::new();
            let shadow_alpha = if p.dark { 0.75 } else { 0.45 };
            push_quad(
                &mut ov,
                Vec3::new(0.02, -0.0005, -0.015),
                0.44,
                0.44,
                [0.0, 0.0, 0.0, shadow_alpha],
                Mark::Glow,
            );
            self.draw_overlay(&vp, &ov);

            self.gl.enable(glow::DEPTH_TEST);
            self.gl.depth_func(glow::LEQUAL);
            self.gl.disable(glow::BLEND);
            self.gl.depth_mask(true);

            // board
            let prog = self.scene_prog;
            self.gl.use_program(Some(prog));
            self.set_mat4(prog, "u_vp", &vp);
            self.set_mat4(prog, "u_light_vp", &light_vp);
            self.set_vec3(prog, "u_eye", p.scene.camera.eye().to_array());
            self.set_vec3(prog, "u_light_dir", Self::light_dir().to_array());
            self.set_f32(prog, "u_exposure", if p.dark { 1.0 } else { 1.08 });
            self.set_i32(prog, "u_tex", 0);
            self.set_i32(prog, "u_shadow", 1);
            self.gl.active_texture(glow::TEXTURE1);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(self.shadow_tex));
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(self.board_tex));
            self.set_mat4(prog, "u_model", &Mat4::IDENTITY);
            self.set_f32(prog, "u_alpha", 1.0);
            self.set_vec4(prog, "u_tint", [0.0; 4]);
            self.set_f32(prog, "u_spec", 0.35);
            self.set_f32(prog, "u_shine", 60.0);
            self.gl.bind_vertex_array(Some(self.board.vao));
            self.gl.draw_elements(glow::TRIANGLES, self.board.count, glow::UNSIGNED_INT, 0);

            // highlights on the board surface
            self.gl.enable(glow::BLEND);
            self.gl.depth_mask(false);
            let mut ov: Vec<f32> = Vec::new();
            for hl in p.highlights {
                let c = scene::square_center(hl.sq) + Vec3::Y * 0.0004;
                let size = match hl.mark {
                    Mark::Glow => scene::SQ * 0.9,
                    _ => scene::SQ * 0.5,
                };
                push_quad(&mut ov, c, size, size, hl.color, hl.mark);
            }
            for (from, to, color) in p.arrows {
                push_arrow(&mut ov, *from, *to, *color);
            }
            if !ov.is_empty() {
                self.draw_overlay(&vp, &ov);
            }
            self.gl.depth_mask(true);

            // pieces: opaque first, then fading ones
            self.gl.use_program(Some(prog));
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(self.pieces_tex));
            self.set_f32(prog, "u_spec", 0.55);
            self.set_f32(prog, "u_shine", 48.0);
            let mut order: Vec<usize> = (0..p.scene.pieces.len()).collect();
            let eye = p.scene.camera.eye();
            order.sort_by(|a, b| {
                let pa = &p.scene.pieces[*a];
                let pb = &p.scene.pieces[*b];
                let ta = pa.alpha < 0.999;
                let tb = pb.alpha < 0.999;
                ta.cmp(&tb).then_with(|| {
                    pb.pos.distance(eye).partial_cmp(&pa.pos.distance(eye)).unwrap()
                })
            });
            for i in order {
                let vpiece = &p.scene.pieces[i];
                if vpiece.alpha <= 0.002 || vpiece.scale <= 0.001 {
                    continue;
                }
                let translucent = vpiece.alpha < 0.999;
                if translucent {
                    self.gl.enable(glow::BLEND);
                } else {
                    self.gl.disable(glow::BLEND);
                }
                let m = vpiece.model_matrix();
                self.set_mat4(prog, "u_model", &m);
                self.set_f32(prog, "u_alpha", vpiece.alpha);
                let tint = if Some(i) == p.selected {
                    let pulse = 0.14 + 0.06 * (p.time * 4.0).sin();
                    [p.accent[0], p.accent[1], p.accent[2], pulse]
                } else if Some(i) == p.hovered {
                    [1.0, 1.0, 1.0, 0.08]
                } else {
                    [0.0; 4]
                };
                self.set_vec4(prog, "u_tint", tint);
                let mesh = &self.pieces[&(vpiece.piece.color, vpiece.piece.role)];
                self.gl.bind_vertex_array(Some(mesh.vao));
                self.gl.draw_elements(glow::TRIANGLES, mesh.count, glow::UNSIGNED_INT, 0);
            }
            self.gl.disable(glow::BLEND);
            self.gl.bind_vertex_array(None);

            // resolve MSAA into GTK's framebuffer
            if let Some(m) = &self.msaa {
                self.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(m.fbo));
                self.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, target_fbo);
                self.gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            }
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, target_fbo);
        }
    }

    fn draw_overlay(&mut self, vp: &Mat4, data: &[f32]) {
        let prog = self.overlay_prog;
        unsafe {
            self.gl.use_program(Some(prog));
            self.set_mat4(prog, "u_vp", vp);
            self.gl.bind_vertex_array(Some(self.overlay_vao));
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.overlay_vbo));
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 4);
            self.gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            self.gl.draw_arrays(glow::TRIANGLES, 0, (data.len() / 10) as i32);
            self.gl.bind_vertex_array(None);
        }
    }

    /// Debug helper: read back the currently bound framebuffer as RGBA (top row first).
    pub fn read_pixels(&self, w: i32, h: i32) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        unsafe {
            self.gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut buf)));
        }
        let row = (w * 4) as usize;
        let mut out = Vec::with_capacity(buf.len());
        for y in (0..h as usize).rev() {
            out.extend_from_slice(&buf[y * row..(y + 1) * row]);
        }
        out
    }

    pub fn destroy(&mut self) {
        unsafe {
            self.gl.delete_program(self.scene_prog);
            self.gl.delete_program(self.shadow_prog);
            self.gl.delete_program(self.bg_prog);
            self.gl.delete_program(self.overlay_prog);
            self.gl.delete_texture(self.board_tex);
            self.gl.delete_texture(self.pieces_tex);
            self.gl.delete_texture(self.shadow_tex);
            self.gl.delete_framebuffer(self.shadow_fbo);
            if let Some(m) = self.msaa.take() {
                self.gl.delete_framebuffer(m.fbo);
                self.gl.delete_renderbuffer(m.color);
                self.gl.delete_renderbuffer(m.depth);
            }
        }
    }
}

fn mark_mode(m: Mark) -> f32 {
    match m {
        Mark::Fill => 0.0,
        Mark::Outline => 1.0,
        Mark::Glow => 3.0,
    }
}

fn push_vertex(out: &mut Vec<f32>, p: Vec3, uv: [f32; 2], c: [f32; 4], mode: f32) {
    out.extend_from_slice(&[p.x, p.y, p.z, uv[0], uv[1], c[0], c[1], c[2], c[3], mode]);
}

fn push_quad(out: &mut Vec<f32>, c: Vec3, hx: f32, hz: f32, color: [f32; 4], mark: Mark) {
    let m = mark_mode(mark);
    let a = c + Vec3::new(-hx, 0.0, -hz);
    let b = c + Vec3::new(hx, 0.0, -hz);
    let cc = c + Vec3::new(hx, 0.0, hz);
    let d = c + Vec3::new(-hx, 0.0, hz);
    push_vertex(out, a, [-1.0, -1.0], color, m);
    push_vertex(out, b, [1.0, -1.0], color, m);
    push_vertex(out, cc, [1.0, 1.0], color, m);
    push_vertex(out, a, [-1.0, -1.0], color, m);
    push_vertex(out, cc, [1.0, 1.0], color, m);
    push_vertex(out, d, [-1.0, 1.0], color, m);
}

fn push_arrow(out: &mut Vec<f32>, from: Square, to: Square, color: [f32; 4]) {
    let y = BOARD_Y + 0.0006;
    let a = scene::square_center(from);
    let b = scene::square_center(to);
    let a = Vec3::new(a.x, y, a.z);
    let b = Vec3::new(b.x, y, b.z);
    let dir = (b - a).normalize_or_zero();
    if dir == Vec3::ZERO {
        return;
    }
    let side = Vec3::new(-dir.z, 0.0, dir.x);
    let shaft_w = scene::SQ * 0.11;
    let head_w = scene::SQ * 0.3;
    let head_l = scene::SQ * 0.42;
    let start = a + dir * scene::SQ * 0.25;
    let tip = b - dir * scene::SQ * 0.12;
    let neck = tip - dir * head_l;
    let s = 5.0;
    let p0 = start + side * shaft_w;
    let p1 = start - side * shaft_w;
    let p2 = neck - side * shaft_w;
    let p3 = neck + side * shaft_w;
    for p in [p0, p1, p2, p0, p2, p3] {
        push_vertex(out, p, [0.0, 0.0], color, s);
    }
    for p in [neck + side * head_w, neck - side * head_w, tip] {
        push_vertex(out, p, [0.0, 0.0], color, s);
    }
}

unsafe fn program(gl: &glow::Context, header: &str, vs: &str, fs: &str) -> Result<glow::Program, String> {
    unsafe {
        let prog = gl.create_program()?;
        let mut shaders = vec![];
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, &format!("{header}{src}"));
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(gl.get_shader_info_log(s));
            }
            gl.attach_shader(prog, s);
            shaders.push(s);
        }
        gl.link_program(prog);
        if !gl.get_program_link_status(prog) {
            return Err(gl.get_program_info_log(prog));
        }
        for s in shaders {
            gl.detach_shader(prog, s);
            gl.delete_shader(s);
        }
        Ok(prog)
    }
}

unsafe fn upload_mesh(gl: &glow::Context, verts: &[f32], idx: &[u32]) -> Result<Mesh, String> {
    unsafe {
        let vao = gl.create_vertex_array()?;
        gl.bind_vertex_array(Some(vao));
        let vbo = gl.create_buffer()?;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        let vb = std::slice::from_raw_parts(verts.as_ptr() as *const u8, verts.len() * 4);
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, vb, glow::STATIC_DRAW);
        let ebo = gl.create_buffer()?;
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
        let ib = std::slice::from_raw_parts(idx.as_ptr() as *const u8, idx.len() * 4);
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, ib, glow::STATIC_DRAW);
        let stride = 8 * 4;
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, 12);
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, stride, 24);
        gl.bind_vertex_array(None);
        Ok(Mesh { vao, count: idx.len() as i32 })
    }
}

unsafe fn upload_texture(gl: &glow::Context, png: &[u8], mipmaps: bool) -> Result<glow::Texture, String> {
    let img = image::load_from_memory(png).map_err(|e| e.to_string())?.to_rgba8();
    let (w, h) = img.dimensions();
    unsafe {
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(img.as_raw())),
        );
        if mipmaps {
            gl.generate_mipmap(glow::TEXTURE_2D);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
        } else {
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        }
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        Ok(tex)
    }
}

/// Ray from the camera through a point in normalized device coordinates.
pub fn screen_ray(scene: &Scene, ndc_x: f32, ndc_y: f32, aspect: f32) -> (Vec3, Vec3) {
    let vp = scene.camera.proj(aspect) * scene.camera.view();
    let inv = vp.inverse();
    let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, -1.0));
    let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
    (near, (far - near).normalize())
}

/// Picks a piece by intersecting a ray with vertical cylinders.
pub fn pick_piece(scene: &Scene, origin: Vec3, dir: Vec3) -> Option<usize> {
    let mut best: Option<(f32, usize)> = None;
    for (i, p) in scene.pieces.iter().enumerate() {
        if p.sq.is_none() || p.alpha < 0.5 {
            continue;
        }
        let c = p.render_pos();
        let r = scene::piece_radius(p.piece.role) * 1.15;
        let h = scene::piece_height(p.piece.role);
        // cylinder x/z intersection
        let ox = origin.x - c.x;
        let oz = origin.z - c.z;
        let a = dir.x * dir.x + dir.z * dir.z;
        let b = 2.0 * (ox * dir.x + oz * dir.z);
        let cc = ox * ox + oz * oz - r * r;
        let disc = b * b - 4.0 * a * cc;
        if a < 1e-9 || disc < 0.0 {
            continue;
        }
        let sq = disc.sqrt();
        let (t0, t1) = ((-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a));
        // overlap with the vertical slab [c.y, c.y + h]
        let (s0, s1) = if dir.y.abs() < 1e-9 {
            if origin.y >= c.y && origin.y <= c.y + h { (f32::NEG_INFINITY, f32::INFINITY) } else { continue }
        } else {
            let ta = (c.y - origin.y) / dir.y;
            let tb = (c.y + h - origin.y) / dir.y;
            (ta.min(tb), ta.max(tb))
        };
        let enter = t0.max(s0);
        let exit = t1.min(s1);
        if enter <= exit && exit > 0.0 {
            let t = enter.max(0.0);
            if best.map_or(true, |(bt, _)| t < bt) {
                best = Some((t, i));
            }
        }
    }
    best.map(|(_, i)| i)
}

/// Intersect a ray with the board plane (optionally raised).
pub fn ray_plane(origin: Vec3, dir: Vec3, y: f32) -> Option<Vec3> {
    if dir.y.abs() < 1e-6 {
        return None;
    }
    let t = (y - origin.y) / dir.y;
    if t < 0.0 {
        return None;
    }
    Some(origin + dir * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shakmaty::{Chess, Position};

    /// Clicking on the projected centre of every square (or piece) must pick it.
    #[test]
    fn picking_round_trip() {
        let mut scene = Scene::new(Chess::default().board(), 0.0);
        scene.update(100.0, 0.016);
        for yaw in [0.0f32, std::f32::consts::PI, 0.7] {
            let cam = &mut scene.camera;
            cam.target_yaw = yaw;
            cam.yaw = yaw;
            cam.pitch = cam.target_pitch;
            cam.dist = cam.target_dist;
            let aspect = 1.4;
            let vp = scene.camera.proj(aspect) * scene.camera.view();
            for sq in Square::ALL {
                let c = scene::square_center(sq);
                let ndc = vp.project_point3(c);
                let (o, d) = screen_ray(&scene, ndc.x, ndc.y, aspect);
                let hit = ray_plane(o, d, BOARD_Y).and_then(scene::square_at);
                assert_eq!(hit, Some(sq), "yaw {yaw} square {sq}");
            }
            for (i, p) in scene.pieces.iter().enumerate() {
                let mid = p.render_pos() + Vec3::Y * scene::piece_height(p.piece.role) * 0.6;
                let ndc = vp.project_point3(mid);
                let (o, d) = screen_ray(&scene, ndc.x, ndc.y, aspect);
                let got = pick_piece(&scene, o, d);
                assert!(got.is_some(), "piece {i} not picked");
                // a piece in front may occlude, but it must be a neighbour at most
                let a = scene.pieces[got.unwrap()].sq.unwrap();
                let b = p.sq.unwrap();
                assert!(a.distance(b) <= 1, "picked {a} for {b}");
            }
        }
    }
}

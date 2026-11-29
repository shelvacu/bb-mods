//! OpenGL drawing for the canvas columns. World-space instance buffers
//! (notes, hold segments, MIDI notes) are uploaded when the chart changes;
//! a frame only sets uniforms and draws visible ranges. Beats are split into
//! integer and fractional f32s so a 2-hour chart keeps sub-pixel precision.

use glow::HasContext;
use pangocairo::{cairo, pango};
use std::collections::HashMap;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct NoteInst {
    pub bhi: f32,
    pub blo: f32,
    pub angle: f32,
    pub kind: f32,
    pub flags: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct SegInst {
    pub b0hi: f32,
    pub b0lo: f32,
    pub a0: f32,
    pub b1hi: f32,
    pub b1lo: f32,
    pub a1: f32,
    pub kind: f32,
    pub flags: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct MidiInst {
    pub bhi: f32,
    pub blo: f32,
    pub len: f32,
    pub key: f32,
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [f32; 4],
}

pub fn split(beat: f64) -> (f32, f32) {
    let hi = beat.floor();
    (hi as f32, (beat - hi) as f32)
}

/// Note kinds, shared with the shader.
pub mod kind {
    pub const BLOCK: f32 = 0.0;
    pub const INVERSE: f32 = 1.0;
    pub const SIDE: f32 = 2.0;
    pub const MINE: f32 = 3.0;
    pub const EXTRA_TAP: f32 = 4.0;
    pub const BOUNCE: f32 = 5.0;
    pub const HOLD: f32 = 6.0;
    pub const MINE_HOLD: f32 = 7.0;
    pub const TRACE: f32 = 8.0;
    pub const OTHER: f32 = 9.0;
    pub const HOLD_TAIL: f32 = 10.0;
    pub const MINE_HOLD_TAIL: f32 = 11.0;
    pub const TRACE_TAIL: f32 = 12.0;
    pub const BOUNCE_GHOST: f32 = 13.0;
    pub const RING: f32 = 14.0;
    pub const LANE: f32 = 15.0;
}

pub const FLAG_TAP: f32 = 1.0;
pub const FLAG_PENDING: f32 = 2.0;

/// Draw modes, shared with the shader.
pub mod mode {
    pub const NORMAL: f32 = 0.0;
    pub const GHOST: f32 = 1.0;
}

const HEADER: &str = r#"#version 330 core
uniform vec2 u_screen;
uniform vec2 u_vbeat;
uniform float u_ppb;
uniform float u_cy;
uniform float u_ax;
uniform float u_ac;
uniform float u_ppd;
uniform float u_copy;
uniform vec2 u_shift;
uniform float u_mode;
uniform float u_nscale;
uniform float u_bscale;
float ypos(vec2 b) { return u_cy - (((b.x - u_vbeat.x) + (b.y - u_vbeat.y)) * u_bscale + u_shift.x) * u_ppb; }
float xpos(float a) { return u_ax + (a + u_copy + u_shift.y - u_ac) * u_ppd; }
vec4 ndc(vec2 p) { return vec4(p.x / u_screen.x * 2.0 - 1.0, 1.0 - p.y / u_screen.y * 2.0, 0.0, 1.0); }
const vec2 CORNER[6] = vec2[](vec2(-1,-1), vec2(1,-1), vec2(1,1), vec2(-1,-1), vec2(1,1), vec2(-1,1));
"#;

const NOTE_VS: &str = r#"
layout(location=0) in vec2 a_beat;
layout(location=1) in float a_angle;
layout(location=2) in float a_kind;
layout(location=3) in float a_flags;
out vec2 v_p;
flat out float v_kind;
flat out float v_flags;
flat out float v_r;
float radius(float k) {
    if (k == 4.0) return 9.0;
    if (k >= 10.0 && k <= 12.0) return 3.5;
    if (k == 8.0) return 4.0;
    if (k == 13.0) return 5.0;
    if (k == 14.0) return 10.0;
    if (k == 15.0) return 5.0;
    return 6.5;
}
void main() {
    float r = radius(a_kind) * (a_kind == 15.0 ? 1.0 : u_nscale);
    vec2 c = CORNER[gl_VertexID];
    float ext = r + 2.5;
    vec2 center = a_kind == 15.0 ? vec2(u_ax, ypos(a_beat)) : vec2(xpos(a_angle), ypos(a_beat));
    v_p = c * ext;
    v_kind = a_kind;
    v_flags = a_flags;
    v_r = r;
    gl_Position = ndc(center + c * ext);
}
"#;

const NOTE_FS: &str = r#"
in vec2 v_p;
flat in float v_kind;
flat in float v_flags;
flat in float v_r;
out vec4 o;
vec3 color(float k) {
    if (k == 0.0) return vec3(0.95);
    if (k == 1.0) return vec3(0.78, 0.55, 1.0);
    if (k == 2.0) return vec3(1.0, 0.66, 0.25);
    if (k == 3.0 || k == 7.0 || k == 11.0) return vec3(1.0, 0.33, 0.33);
    if (k == 4.0) return vec3(0.35, 0.9, 1.0);
    if (k == 5.0 || k == 13.0) return vec3(0.45, 1.0, 0.5);
    if (k == 6.0 || k == 10.0) return vec3(0.55, 0.8, 1.0);
    if (k == 8.0 || k == 12.0) return vec3(0.7);
    if (k == 14.0) return vec3(1.0, 0.85, 0.2);
    if (k == 15.0) return vec3(0.8, 0.75, 0.6);
    return vec3(1.0, 0.4, 0.9);
}
void main() {
    float k = v_kind;
    vec2 p = v_p;
    float r = v_r;
    float d;
    bool hollow = false;
    if (k == 0.0 || k == 6.0 || k == 7.0 || k == 1.0) {
        d = max(abs(p.x), abs(p.y)) - r;
        hollow = k == 1.0;
    } else if (k == 2.0) {
        d = (abs(p.x) + abs(p.y)) * 0.7071 - r * 0.85;
    } else if (k == 4.0) {
        d = max(abs(p.x) - r, abs(p.y) - 2.0);
    } else if (k == 13.0 || k == 14.0) {
        d = abs(length(p) - r) - 1.3;
    } else if (k == 15.0) {
        d = (abs(p.x) + abs(p.y)) * 0.7071 - r * 0.8;
    } else {
        d = length(p) - r;
    }
    float aa = clamp(0.5 - d, 0.0, 1.0);
    if (aa <= 0.0) discard;
    vec3 c = color(k);
    // dark rim
    float rim = smoothstep(-2.2, -1.2, d);
    if (k != 13.0 && k != 14.0) c = mix(c, c * 0.25, rim * 0.8);
    if (hollow && d < -3.0) c = vec3(0.12, 0.08, 0.2);
    if (k == 3.0 && min(abs(p.x - p.y), abs(p.x + p.y)) < 1.3 && d < -1.5) c = vec3(0.25, 0.0, 0.0);
    if (mod(v_flags, 2.0) >= 1.0 && length(p) < 2.2) c = vec3(0.1);
    float a = aa;
    if (mod(floor(v_flags / 2.0), 2.0) >= 1.0) { c = mix(c, vec3(0.35, 0.6, 1.0), 0.6); a *= 0.8; }
    if (u_mode == 1.0) a *= 0.45;
    if (u_mode == 2.0) a *= 0.22;
    o = vec4(c * a, a);
}
"#;

const SEG_VS: &str = r#"
layout(location=0) in vec2 a_b0;
layout(location=1) in float a_a0;
layout(location=2) in vec2 a_b1;
layout(location=3) in float a_a1;
layout(location=4) in float a_kind;
layout(location=5) in float a_flags;
out float v_side;
flat out float v_kind;
flat out float v_flags;
flat out float v_w;
void main() {
    vec2 p0 = vec2(xpos(a_a0), ypos(a_b0));
    vec2 p1 = vec2(xpos(a_a1), ypos(a_b1));
    vec2 d = p1 - p0;
    float len = length(d);
    vec2 dir = len > 0.001 ? d / len : vec2(0.0, -1.0);
    vec2 n = vec2(-dir.y, dir.x);
    float w = (a_kind == 2.0 ? 1.6 : 3.2) * u_nscale;
    if (mod(floor(a_flags / 4.0), 2.0) >= 1.0) w += 2.0;
    w += 1.0;
    vec2 c = CORNER[gl_VertexID];
    vec2 along = c.y < 0.0 ? p0 - dir * 0.5 : p1 + dir * 0.5;
    v_side = c.x * w;
    v_kind = a_kind;
    v_flags = a_flags;
    v_w = w - 1.0;
    gl_Position = ndc(along + n * c.x * w);
}
"#;

const SEG_FS: &str = r#"
in float v_side;
flat in float v_kind;
flat in float v_flags;
flat in float v_w;
out vec4 o;
void main() {
    float d = abs(v_side) - v_w;
    float a = clamp(0.5 - d, 0.0, 1.0);
    vec3 c = v_kind == 1.0 ? vec3(1.0, 0.33, 0.33) : (v_kind == 2.0 ? vec3(0.65) : vec3(0.55, 0.8, 1.0));
    if (mod(floor(v_flags / 4.0), 2.0) >= 1.0) c = mix(c, vec3(1.0, 0.85, 0.2), 0.7);
    if (mod(floor(v_flags / 2.0), 2.0) >= 1.0) { c = mix(c, vec3(0.35, 0.6, 1.0), 0.6); a *= 0.8; }
    a *= 0.85;
    if (u_mode == 1.0) a *= 0.45;
    if (u_mode == 2.0) a *= 0.22;
    o = vec4(c * a, a);
}
"#;

const MIDI_VS: &str = r#"
layout(location=0) in vec2 a_beat;
layout(location=1) in float a_len;
layout(location=2) in float a_key;
layout(location=3) in vec4 a_color;
uniform float u_mx;
uniform float u_kmin;
uniform float u_kw;
out vec4 v_color;
void main() {
    float y0 = ypos(a_beat);
    float y1 = y0 - a_len * u_bscale * u_ppb;
    if (y0 - y1 < 1.0) y1 = y0 - 1.0;
    float x0 = u_mx + (a_key - u_kmin) * u_kw;
    float x1 = x0 + max(u_kw - 1.0, 1.0);
    vec2 c = CORNER[gl_VertexID] * 0.5 + 0.5;
    v_color = a_color;
    gl_Position = ndc(vec2(mix(x0, x1, c.x), mix(y0, y1, c.y)));
}
"#;

const FLAT_FS: &str = r#"
in vec4 v_color;
out vec4 o;
void main() { o = vec4(v_color.rgb * v_color.a, v_color.a); }
"#;

const RECT_VS: &str = r#"
layout(location=0) in vec4 a_rect;
layout(location=1) in vec4 a_color;
out vec4 v_color;
void main() {
    vec2 c = CORNER[gl_VertexID] * 0.5 + 0.5;
    v_color = a_color;
    gl_Position = ndc(a_rect.xy + c * a_rect.zw);
}
"#;

const TEX_VS: &str = r#"
layout(location=0) in vec4 a_v;
out vec2 v_uv;
void main() { v_uv = a_v.zw; gl_Position = ndc(a_v.xy); }
"#;

const SPEC_FS: &str = r#"
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_range;
uniform float u_off[128];
out vec4 o;
vec3 magma(float t) {
    const vec3 c0 = vec3(-0.002136485053939582, -0.000749655052795221, -0.005386127855323933);
    const vec3 c1 = vec3(0.2516605407371642, 0.6775232436837668, 2.494026599312351);
    const vec3 c2 = vec3(8.353717279216625, -3.577719514958484, 0.3144679030132573);
    const vec3 c3 = vec3(-27.66873308576866, 14.26473078096533, -13.64921318813922);
    const vec3 c4 = vec3(52.17613981234068, -27.94360607168351, 12.94416944238394);
    const vec3 c5 = vec3(-50.76852536473588, 29.04658282127291, 4.23415299384598);
    const vec3 c6 = vec3(18.65570506591883, -11.48977351997711, -5.601961508734096);
    return c0 + t * (c1 + t * (c2 + t * (c3 + t * (c4 + t * (c5 + t * c6)))));
}
void main() {
    float q = texture(u_tex, v_uv).r;
    float db = q * 120.0 - 120.0 + u_off[clamp(int(v_uv.x * 128.0), 0, 127)];
    float t = clamp((db - u_range.x) / (u_range.y - u_range.x), 0.0, 1.0);
    o = vec4(clamp(magma(t), 0.0, 1.0), 1.0);
}
"#;

const TEXT_FS: &str = r#"
in vec2 v_uv;
uniform sampler2D u_tex;
uniform vec4 u_color;
out vec4 o;
void main() { o = texture(u_tex, v_uv) * u_color; }
"#;

struct Prog {
    p: glow::Program,
    loc: HashMap<&'static str, glow::UniformLocation>,
}

unsafe fn compile(gl: &glow::Context, vs: &str, fs: &str, names: &[&'static str]) -> Prog {
    unsafe {
        let p = gl.create_program().unwrap();
        for (ty, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let s = gl.create_shader(ty).unwrap();
            gl.shader_source(s, &format!("{HEADER}{src}"));
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                panic!("shader: {}", gl.get_shader_info_log(s));
            }
            gl.attach_shader(p, s);
            gl.delete_shader(s);
        }
        gl.link_program(p);
        if !gl.get_program_link_status(p) {
            panic!("link: {}", gl.get_program_info_log(p));
        }
        let mut loc = HashMap::new();
        for n in [
            "u_screen", "u_vbeat", "u_ppb", "u_cy", "u_ax", "u_ac", "u_ppd", "u_copy", "u_shift", "u_mode", "u_nscale", "u_bscale",
        ]
        .iter()
        .chain(names)
        {
            if let Some(l) = gl.get_uniform_location(p, n) {
                loc.insert(*n, l);
            }
        }
        Prog { p, loc }
    }
}

/// An instance buffer and the VAO that reads it. `attrs` are
/// (location, components) of consecutive f32s.
struct Slot {
    vao: glow::VertexArray,
    buf: glow::Buffer,
    cap: usize,
    len: usize,
    stride: i32,
    attrs: &'static [(u32, i32)],
    instanced: bool,
}

impl Slot {
    unsafe fn new(gl: &glow::Context, attrs: &'static [(u32, i32)], instanced: bool) -> Slot {
        unsafe {
            let vao = gl.create_vertex_array().unwrap();
            let buf = gl.create_buffer().unwrap();
            let stride = attrs.iter().map(|a| a.1).sum::<i32>() * 4;
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buf));
            for &(loc, _) in attrs {
                gl.enable_vertex_attrib_array(loc);
                if instanced {
                    gl.vertex_attrib_divisor(loc, 1);
                }
            }
            let s = Slot { vao, buf, cap: 0, len: 0, stride, attrs, instanced };
            s.point(gl, 0);
            gl.bind_vertex_array(None);
            s
        }
    }

    unsafe fn point(&self, gl: &glow::Context, first: usize) {
        unsafe {
            let mut off = first as i32 * self.stride;
            for &(loc, n) in self.attrs {
                gl.vertex_attrib_pointer_f32(loc, n, glow::FLOAT, false, self.stride, off);
                off += n * 4;
            }
        }
    }

    unsafe fn upload<T: Copy>(&mut self, gl: &glow::Context, data: &[T]) {
        unsafe {
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, std::mem::size_of_val(data));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buf));
            if data.len() > self.cap {
                self.cap = data.len().next_power_of_two();
                gl.buffer_data_size(glow::ARRAY_BUFFER, (self.cap * self.stride as usize) as i32, glow::DYNAMIC_DRAW);
            }
            gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
            self.len = data.len();
        }
    }

    /// Draws `count` items from `first`.
    unsafe fn draw(&self, gl: &glow::Context, first: usize, count: usize) {
        unsafe {
            let count = count.min(self.len.saturating_sub(first));
            if count == 0 {
                return;
            }
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.buf));
            if self.instanced {
                self.point(gl, first);
                gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6, count as i32);
            } else {
                self.point(gl, 0);
                gl.draw_arrays(glow::TRIANGLES, first as i32, count as i32);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum NoteSlot {
    Base,
    Sel,
    Moving,
    Pending,
    Ghost,
    Lane,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SegSlot {
    Base,
    Moving,
    Pending,
    Ghost,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MidiSlot {
    Notes,
    Guides,
    Sel,
}

/// Per-frame world mapping.
#[derive(Clone, Copy, Default)]
pub struct World {
    pub vbeat: f64,
    pub ppb: f64,
    pub cy: f64,
    pub ax: f64,
    pub ac: f64,
    pub ppd: f64,
}

struct TextTex {
    tex: glow::Texture,
    w: f32,
    h: f32,
    used: u64,
}

pub struct SpecTiles {
    pub key: String,
    pub tiles: Vec<Vec<Option<glow::Texture>>>,
}

pub struct Renderer {
    pub gl: glow::Context,
    note: Prog,
    seg: Prog,
    midi: Prog,
    rect: Prog,
    spec: Prog,
    text: Prog,
    notes: HashMap<NoteSlot, Slot>,
    segs: HashMap<SegSlot, Slot>,
    midis: HashMap<MidiSlot, Slot>,
    rects: Slot,
    texq: Slot,
    texts: HashMap<String, TextTex>,
    frame: u64,
    pub spec_tiles: SpecTiles,
    screen: (f32, f32),
    scale: f32,
    world: World,
    map: Option<crate::timing::MapSeg>,
    font: pango::FontDescription,
}

const NOTE_ATTRS: &[(u32, i32)] = &[(0, 2), (1, 1), (2, 1), (3, 1)];
const SEG_ATTRS: &[(u32, i32)] = &[(0, 2), (1, 1), (2, 2), (3, 1), (4, 1), (5, 1)];
const MIDI_ATTRS: &[(u32, i32)] = &[(0, 2), (1, 1), (2, 1), (3, 4)];
const RECT_ATTRS: &[(u32, i32)] = &[(0, 4), (1, 4)];
const TEX_ATTRS: &[(u32, i32)] = &[(0, 4)];

impl Renderer {
    pub fn new(gl: glow::Context) -> Renderer {
        unsafe {
            let note = compile(&gl, NOTE_VS, NOTE_FS, &[]);
            let seg = compile(&gl, SEG_VS, SEG_FS, &[]);
            let midi = compile(&gl, MIDI_VS, FLAT_FS, &["u_mx", "u_kmin", "u_kw"]);
            let rect = compile(&gl, RECT_VS, FLAT_FS, &[]);
            let spec = compile(&gl, TEX_VS, SPEC_FS, &["u_tex", "u_range", "u_off"]);
            let text = compile(&gl, TEX_VS, TEXT_FS, &["u_tex", "u_color"]);
            let mut notes = HashMap::new();
            for s in [NoteSlot::Base, NoteSlot::Sel, NoteSlot::Moving, NoteSlot::Pending, NoteSlot::Ghost, NoteSlot::Lane] {
                notes.insert(s, Slot::new(&gl, NOTE_ATTRS, true));
            }
            let mut segs = HashMap::new();
            for s in [SegSlot::Base, SegSlot::Moving, SegSlot::Pending, SegSlot::Ghost] {
                segs.insert(s, Slot::new(&gl, SEG_ATTRS, true));
            }
            let mut midis = HashMap::new();
            for s in [MidiSlot::Notes, MidiSlot::Guides, MidiSlot::Sel] {
                midis.insert(s, Slot::new(&gl, MIDI_ATTRS, true));
            }
            let rects = Slot::new(&gl, RECT_ATTRS, true);
            let texq = Slot::new(&gl, TEX_ATTRS, false);
            Renderer {
                gl,
                note,
                seg,
                midi,
                rect,
                spec,
                text,
                notes,
                segs,
                midis,
                rects,
                texq,
                texts: HashMap::new(),
                frame: 0,
                spec_tiles: SpecTiles { key: String::new(), tiles: Vec::new() },
                screen: (1.0, 1.0),
                scale: 1.0,
                world: World::default(),
                map: None,
                font: pango::FontDescription::from_string("Sans 9"),
            }
        }
    }

    pub fn upload_notes(&mut self, s: NoteSlot, d: &[NoteInst]) {
        unsafe { self.notes.get_mut(&s).unwrap().upload(&self.gl, d) }
    }
    pub fn upload_segs(&mut self, s: SegSlot, d: &[SegInst]) {
        unsafe { self.segs.get_mut(&s).unwrap().upload(&self.gl, d) }
    }
    pub fn upload_midi(&mut self, s: MidiSlot, d: &[MidiInst]) {
        unsafe { self.midis.get_mut(&s).unwrap().upload(&self.gl, d) }
    }

    pub fn begin(&mut self, w: f32, h: f32, scale: f32) {
        self.frame += 1;
        self.screen = (w, h);
        self.scale = scale;
        unsafe {
            let gl = &self.gl;
            gl.viewport(0, 0, (w * scale) as i32, (h * scale) as i32);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.clear_color(0.07, 0.07, 0.085, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    pub fn set_world(&mut self, w: World) {
        self.world = w;
    }

    /// Draws beats moved by `m` until reset with `None`.
    pub fn set_map(&mut self, m: Option<crate::timing::MapSeg>) {
        self.map = m;
    }

    /// Restricts drawing to a logical-pixel rectangle.
    pub fn clip(&self, r: Option<(f32, f32, f32, f32)>) {
        unsafe {
            match r {
                None => self.gl.disable(glow::SCISSOR_TEST),
                Some((x, y, w, h)) => {
                    let s = self.scale;
                    self.gl.enable(glow::SCISSOR_TEST);
                    self.gl.scissor(
                        (x * s) as i32,
                        ((self.screen.1 - y - h) * s) as i32,
                        (w * s).max(0.0) as i32,
                        (h * s).max(0.0) as i32,
                    );
                }
            }
        }
    }

    unsafe fn use_world(&self, p: &Prog, copy: f64, shift: (f64, f64), mode: f32) {
        unsafe {
            let gl = &self.gl;
            let w = &self.world;
            gl.use_program(Some(p.p));
            let u = |n: &str| p.loc.get(n);
            gl.uniform_2_f32(u("u_screen"), self.screen.0, self.screen.1);
            // the old beat that lands at the view's beat, so offsets stay small
            let (vb, sc) = self.map.map_or((w.vbeat, 1.0), |m| (m.inv(w.vbeat), m.scale));
            let (hi, lo) = split(vb);
            gl.uniform_2_f32(u("u_vbeat"), hi, lo);
            gl.uniform_1_f32(u("u_bscale"), sc as f32);
            gl.uniform_1_f32(u("u_ppb"), w.ppb as f32);
            gl.uniform_1_f32(u("u_cy"), w.cy as f32);
            gl.uniform_1_f32(u("u_ax"), w.ax as f32);
            // keeps u_ac - angle small, the ac/copy offsets large ones cancel on the CPU
            gl.uniform_1_f32(u("u_ac"), 0.0);
            gl.uniform_1_f32(u("u_ppd"), w.ppd as f32);
            gl.uniform_1_f32(u("u_copy"), (copy - w.ac) as f32);
            gl.uniform_2_f32(u("u_shift"), shift.0 as f32, shift.1 as f32);
            gl.uniform_1_f32(u("u_mode"), mode);
            // shrink notes once beats are closer than they are big
            gl.uniform_1_f32(u("u_nscale"), (w.ppb / 36.0).clamp(0.3, 1.0) as f32);
        }
    }

    pub fn draw_notes(&self, s: NoteSlot, first: usize, count: usize, copy: f64, shift: (f64, f64), mode: f32) {
        unsafe {
            self.use_world(&self.note, copy, shift, mode);
            self.notes[&s].draw(&self.gl, first, count);
        }
    }

    pub fn draw_segs(&self, s: SegSlot, first: usize, count: usize, copy: f64, shift: (f64, f64), mode: f32) {
        unsafe {
            self.use_world(&self.seg, copy, shift, mode);
            self.segs[&s].draw(&self.gl, first, count);
        }
    }

    pub fn draw_midi(&self, s: MidiSlot, first: usize, count: usize, mx: f32, kmin: f32, kw: f32) {
        unsafe {
            self.use_world(&self.midi, 0.0, (0.0, 0.0), 0.0);
            let gl = &self.gl;
            gl.uniform_1_f32(self.midi.loc.get("u_mx"), mx);
            gl.uniform_1_f32(self.midi.loc.get("u_kmin"), kmin);
            gl.uniform_1_f32(self.midi.loc.get("u_kw"), kw);
            self.midis[&s].draw(gl, first, count);
        }
    }

    pub fn draw_rects(&mut self, rects: &[Rect]) {
        if rects.is_empty() {
            return;
        }
        unsafe {
            self.rects.upload(&self.gl, rects);
            self.use_world(&self.rect, 0.0, (0.0, 0.0), 0.0);
            self.rects.draw(&self.gl, 0, rects.len());
        }
    }

    pub fn spec_tile_upload(&mut self, level: usize, tile: usize, data: &[u8], rows: usize) {
        unsafe {
            let gl = &self.gl;
            let tiles = &mut self.spec_tiles.tiles;
            while tiles.len() <= level {
                tiles.push(Vec::new());
            }
            while tiles[level].len() <= tile {
                tiles[level].push(None);
            }
            let tex = match tiles[level][tile] {
                Some(t) => t,
                None => {
                    let t = gl.create_texture().unwrap();
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::R8 as i32,
                        crate::spectro::BINS as i32,
                        crate::spectro::TILE as i32,
                        0,
                        glow::RED,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None),
                    );
                    for (p, v) in [
                        (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                        (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    ] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                    }
                    tiles[level][tile] = Some(t);
                    t
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                crate::spectro::BINS as i32,
                rows as i32,
                glow::RED,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(data)),
            );
        }
    }

    pub fn spec_clear(&mut self, key: &str) {
        unsafe {
            for l in self.spec_tiles.tiles.drain(..) {
                for t in l.into_iter().flatten() {
                    self.gl.delete_texture(t);
                }
            }
        }
        self.spec_tiles.key = key.to_string();
    }

    /// quads: (x, y, u, v) triangles for one tile
    pub fn draw_spec(&mut self, level: usize, tile: usize, verts: &[[f32; 4]], range: (f32, f32), off: &[f32]) {
        let Some(Some(tex)) = self.spec_tiles.tiles.get(level).and_then(|l| l.get(tile)) else { return };
        let tex = *tex;
        unsafe {
            self.texq.upload(&self.gl, verts);
            self.use_world(&self.spec, 0.0, (0.0, 0.0), 0.0);
            let gl = &self.gl;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(self.spec.loc.get("u_tex"), 0);
            gl.uniform_2_f32(self.spec.loc.get("u_range"), range.0, range.1);
            gl.uniform_1_f32_slice(self.spec.loc.get("u_off"), off);
            self.texq.draw(gl, 0, verts.len());
        }
    }

    fn text_tex(&mut self, s: &str) -> Option<(glow::Texture, f32, f32)> {
        if let Some(t) = self.texts.get_mut(s) {
            t.used = self.frame;
            return Some((t.tex, t.w, t.h));
        }
        if self.texts.len() > 3000 {
            let frame = self.frame;
            let gl = &self.gl;
            self.texts.retain(|_, t| {
                let keep = frame - t.used < 120;
                if !keep {
                    unsafe { gl.delete_texture(t.tex) };
                }
                keep
            });
        }
        let scale = self.scale as f64;
        let measure = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).ok()?;
        let cr = cairo::Context::new(&measure).ok()?;
        let layout = pangocairo::functions::create_layout(&cr);
        layout.set_font_description(Some(&self.font));
        layout.set_text(s);
        let (_, logical) = layout.pixel_extents();
        let (lw, lh) = (logical.width().max(1), logical.height().max(1));
        let (pw, ph) = ((lw as f64 * scale).ceil() as i32 + 2, (lh as f64 * scale).ceil() as i32 + 2);
        let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, pw, ph).ok()?;
        {
            let cr = cairo::Context::new(&surf).ok()?;
            cr.scale(scale, scale);
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            let layout = pangocairo::functions::create_layout(&cr);
            layout.set_font_description(Some(&self.font));
            layout.set_text(s);
            cr.move_to(1.0 / scale, 1.0 / scale);
            pangocairo::functions::show_layout(&cr, &layout);
        }
        surf.flush();
        let stride = surf.stride();
        let data = surf.data().ok()?;
        let tex = unsafe {
            let gl = &self.gl;
            let t = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, stride / 4);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                pw,
                ph,
                0,
                glow::BGRA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&data)),
            );
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            t
        };
        let (w, h) = (pw as f32 / self.scale, ph as f32 / self.scale);
        self.texts.insert(s.to_string(), TextTex { tex, w, h, used: self.frame });
        Some((tex, w, h))
    }

    /// `align`: 0 left, 0.5 centre, 1 right of x; y is the top.
    pub fn draw_text(&mut self, s: &str, x: f32, y: f32, align: f32, color: [f32; 4]) {
        let Some((tex, w, h)) = self.text_tex(s) else { return };
        let x = (x - w * align).round();
        let y = y.round();
        let v = [
            [x, y, 0.0, 0.0],
            [x + w, y, 1.0, 0.0],
            [x + w, y + h, 1.0, 1.0],
            [x, y, 0.0, 0.0],
            [x + w, y + h, 1.0, 1.0],
            [x, y + h, 0.0, 1.0],
        ];
        unsafe {
            self.texq.upload(&self.gl, &v);
            self.use_world(&self.text, 0.0, (0.0, 0.0), 0.0);
            let gl = &self.gl;
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(self.text.loc.get("u_tex"), 0);
            let c = color;
            gl.uniform_4_f32(self.text.loc.get("u_color"), c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]);
            self.texq.draw(gl, 0, 6);
        }
    }
}

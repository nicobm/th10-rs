//! Core-side draw output: texture table and ordered draw commands, decoupled
//! from `wgpu` so the deterministic core can be exercised headlessly.

use std::sync::Arc;

pub const SCREEN_W: f32 = 640.0;
pub const SCREEN_H: f32 = 480.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    /// Clip-space position.
    pub pos: [f32; 4],
    pub uv: [f32; 2],
    /// BGRA bytes, matching D3DCOLOR.
    pub color: [u8; 4],
    /// D3D9 `D3DRS_FOGCOLOR` BGRA bytes.
    pub fog_color: [u8; 4],
    /// D3D9 linear vertex-fog factor: 1 = no fog, 0 = full fog.
    pub fog_factor: f32,
}

impl Vertex {
    /// Screen-space pixel position (640x480 top-left origin) converted to
    /// wgpu clip space.
    pub fn screen(x: f32, y: f32, z: f32, u: f32, v: f32, color: [u8; 4]) -> Self {
        Self {
            pos: [x / (SCREEN_W * 0.5) - 1.0, 1.0 - y / (SCREEN_H * 0.5), z, 1.0],
            uv: [u, v],
            color,
            fog_color: [0; 4],
            fog_factor: 1.0,
        }
    }

    pub fn with_fog(mut self, fog_color: [u8; 4], fog_factor: f32) -> Self {
        self.fog_color = fog_color;
        self.fog_factor = fog_factor;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        w: SCREEN_W,
        h: SCREEN_H,
    };
    pub const PLAYFIELD: Self = Self {
        x: 32.0,
        y: 16.0,
        w: 384.0,
        h: 448.0,
    };

    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TexId(pub u32);

impl TexId {
    pub const WHITE: Self = Self(0);
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Alpha,
    Add,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    /// RGBA8 rows, top to bottom.
    pub rgba: Arc<[u8]>,
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
pub enum DrawCmd {
    Quad {
        texture: Option<TexId>,
        vertices: [Vertex; 4],
        blend: Blend,
        point_filter: bool,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        color: [u8; 4],
        scale: f32,
    },
    Clear {
        rect: Rect,
        color: [u8; 4],
    },
    Scissor(Option<Rect>),
}

#[derive(Clone, Debug)]
pub struct Recorder {
    pub textures: Vec<TextureData>,
    pub cmds: Vec<DrawCmd>,
    pub viewport: Rect,
    pub clear_color: [u8; 4],
    pub frame: u64,
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new()
    }
}

impl Recorder {
    pub fn new() -> Self {
        let white = TextureData {
            width: 1,
            height: 1,
            rgba: Arc::from([255u8, 255, 255, 255]),
            label: Some("white".into()),
        };
        Self {
            textures: vec![white],
            cmds: Vec::new(),
            viewport: Rect::FULL,
            clear_color: [0, 0, 0, 255],
            frame: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.cmds.clear();
        self.viewport = Rect::FULL;
        self.clear_color = [0, 0, 0, 255];
        self.frame += 1;
    }

    pub fn add_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: Arc<[u8]>,
        label: Option<String>,
    ) -> TexId {
        let id = TexId(self.textures.len() as u32);
        self.textures.push(TextureData {
            width,
            height,
            rgba,
            label,
        });
        id
    }

    pub fn set_texture(&mut self, id: TexId, data: TextureData) {
        if let Some(slot) = self.textures.get_mut(id.index()) {
            *slot = data;
        }
    }

    pub fn draw_quad(
        &mut self,
        texture: Option<TexId>,
        vertices: [Vertex; 4],
        blend: Blend,
        point_filter: bool,
    ) {
        self.cmds.push(DrawCmd::Quad {
            texture,
            vertices,
            blend,
            point_filter,
        });
    }

    /// Screen-space rectangle in pixel coordinates; color BGRA.
    pub fn draw_rect(&mut self, rect: Rect, color: [u8; 4], blend: Blend) {
        self.draw_rect_gradient(rect, [color; 4], blend);
    }

    /// Screen-space untextured rectangle with per-corner BGRA colours in
    /// top-left, top-right, bottom-left, bottom-right order
    /// (`AnmFloatRectView::DrawGradient` / `DrawColoredRectangle`).
    pub fn draw_rect_gradient(
        &mut self,
        rect: Rect,
        colors: [[u8; 4]; 4],
        blend: Blend,
    ) {
        let (x0, y0) = (rect.x, rect.y);
        let (x1, y1) = (rect.x + rect.w, rect.y + rect.h);
        let v = [
            Vertex::screen(x0, y0, 0.0, 0.0, 0.0, colors[0]),
            Vertex::screen(x1, y0, 0.0, 1.0, 0.0, colors[1]),
            Vertex::screen(x0, y1, 0.0, 0.0, 1.0, colors[2]),
            Vertex::screen(x1, y1, 0.0, 1.0, 1.0, colors[3]),
        ];
        self.draw_quad(None, v, blend, false);
    }

    /// Adds a screen-space text draw (rasterized by the renderer).
    pub fn draw_text(
        &mut self,
        x: f32,
        y: f32,
        text: impl Into<String>,
        color: [u8; 4],
        scale: f32,
    ) {
        self.cmds.push(DrawCmd::Text {
            x,
            y,
            text: text.into(),
            color,
            scale,
        });
    }

    pub fn clear(&mut self, rect: Rect, color: [u8; 4]) {
        self.cmds.push(DrawCmd::Clear { rect, color });
    }

    /// Sets (or clears) the framebuffer scissor rectangle for following draws.
    pub fn set_scissor(&mut self, rect: Option<Rect>) {
        self.cmds.push(DrawCmd::Scissor(rect));
    }
}

/// Minimal renderer interface used by the app and tests.
pub trait Renderer {
    fn render(&mut self, list: &Recorder) -> anyhow::Result<()>;
}

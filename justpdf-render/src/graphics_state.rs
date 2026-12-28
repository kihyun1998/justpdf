use std::sync::Arc;

use justpdf_core::color::{Color, ColorSpace};
use justpdf_core::object::{IndirectRef, PdfObject};
use tiny_skia::Mask;

/// Soft mask type (Luminosity or Alpha).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoftMaskSubtype {
    Luminosity,
    Alpha,
}

/// A page-sized mask shared between graphics states: cloning shares it, and
/// [`SharedMask::make_mut`] copies it only while it is shared.
#[derive(Clone)]
pub struct SharedMask(Arc<Mask>);

impl SharedMask {
    pub fn new(mask: Mask) -> Self {
        Self(Arc::new(mask))
    }

    pub fn mask(&self) -> &Mask {
        &self.0
    }

    pub fn make_mut(&mut self) -> &mut Mask {
        Arc::make_mut(&mut self.0)
    }

    /// Whether `self` and `other` share one mask.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for SharedMask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedMask({}x{})", self.0.width(), self.0.height())
    }
}

/// A resolved soft mask ready for use during rendering.
/// Contains a tiny_skia::Mask derived from rendering the mask form XObject.
#[derive(Clone)]
pub struct SoftMask {
    pub mask: SharedMask,
    pub subtype: SoftMaskSubtype,
}

impl std::fmt::Debug for SoftMask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoftMask")
            .field("subtype", &self.subtype)
            .field("mask_size", &"<Mask>")
            .finish()
    }
}

/// 2D affine transformation matrix [a b 0; c d 0; e f 1].
/// PDF row-vector convention: point × matrix.
#[derive(Debug, Clone, Copy)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Matrix {
    pub fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// self × other
    pub fn concat(&self, other: &Matrix) -> Matrix {
        Matrix {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.e * other.a + self.f * other.c + other.e,
            f: self.e * other.b + self.f * other.d + other.f,
        }
    }

    pub fn transform_point(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    pub fn translate(tx: f64, ty: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: tx,
            f: ty,
        }
    }

    pub fn scale(sx: f64, sy: f64) -> Self {
        Self {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: 0.0,
            f: 0.0,
        }
    }

    /// Convert to tiny-skia Transform.
    pub fn to_skia(&self) -> tiny_skia::Transform {
        tiny_skia::Transform::from_row(
            self.a as f32,
            self.b as f32,
            self.c as f32,
            self.d as f32,
            self.e as f32,
            self.f as f32,
        )
    }

    /// The length a unit along y becomes: the font size, for a matrix from a
    /// 1 em glyph space.
    pub fn font_size_scale(&self) -> f64 {
        self.c.hypot(self.d)
    }
}

/// How deep Form XObjects, Type3 glyphs, pattern tiles and soft mask forms nest
/// inside one another: a stream inside more than this many others is skipped.
pub(crate) const MAX_NESTING_DEPTH: u32 = 10;

/// The font `Tf` selected: its dictionary's reference, or for a direct
/// dictionary, what holds the `/Font` entry and its name there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontKey {
    Object(IndirectRef),
    Direct {
        holder: Option<FontHolder>,
        name: Vec<u8>,
    },
}

/// What holds a direct font dictionary: the nearest indirect object, or the
/// `/Resources` of a Type3 font that is itself a direct dictionary.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FontHolder {
    Object(IndirectRef),
    Type3(Box<FontKey>),
}

impl From<FontKey> for FontHolder {
    fn from(key: FontKey) -> Self {
        match key {
            FontKey::Object(r) => Self::Object(r),
            direct => Self::Type3(Box::new(direct)),
        }
    }
}

/// The pattern `scn`/`SCN` selected.
#[derive(Debug, Clone)]
pub struct PatternSelection {
    /// The pattern's reference; `None` for a direct pattern dictionary.
    pub obj_ref: Option<IndirectRef>,
    pub object: Arc<PdfObject>,
}

/// Text state parameters (PDF spec 9.3).
#[derive(Debug, Clone)]
pub struct TextState {
    pub char_spacing: f64,
    pub word_spacing: f64,
    pub horiz_scaling: f64,
    pub leading: f64,
    pub font: Option<FontKey>,
    pub font_size: f64,
    pub text_rise: f64,
    pub render_mode: i64,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            char_spacing: 0.0,
            word_spacing: 0.0,
            horiz_scaling: 1.0,
            leading: 0.0,
            font: None,
            font_size: 12.0,
            text_rise: 0.0,
            render_mode: 0,
        }
    }
}

/// Line cap style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineCap {
    Butt = 0,
    Round = 1,
    Square = 2,
}

/// Line join style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineJoin {
    Miter = 0,
    Round = 1,
    Bevel = 2,
}

/// PDF blend mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl PdfBlendMode {
    pub fn from_name(name: &[u8]) -> Self {
        match name {
            b"Multiply" => Self::Multiply,
            b"Screen" => Self::Screen,
            b"Overlay" => Self::Overlay,
            b"Darken" => Self::Darken,
            b"Lighten" => Self::Lighten,
            b"ColorDodge" => Self::ColorDodge,
            b"ColorBurn" => Self::ColorBurn,
            b"HardLight" => Self::HardLight,
            b"SoftLight" => Self::SoftLight,
            b"Difference" => Self::Difference,
            b"Exclusion" => Self::Exclusion,
            b"Hue" => Self::Hue,
            b"Saturation" => Self::Saturation,
            b"Color" => Self::Color,
            b"Luminosity" => Self::Luminosity,
            _ => Self::Normal,
        }
    }

    pub fn to_skia(self) -> tiny_skia::BlendMode {
        match self {
            Self::Normal => tiny_skia::BlendMode::SourceOver,
            Self::Multiply => tiny_skia::BlendMode::Multiply,
            Self::Screen => tiny_skia::BlendMode::Screen,
            Self::Overlay => tiny_skia::BlendMode::Overlay,
            Self::Darken => tiny_skia::BlendMode::Darken,
            Self::Lighten => tiny_skia::BlendMode::Lighten,
            Self::ColorDodge => tiny_skia::BlendMode::ColorDodge,
            Self::ColorBurn => tiny_skia::BlendMode::ColorBurn,
            Self::HardLight => tiny_skia::BlendMode::HardLight,
            Self::SoftLight => tiny_skia::BlendMode::SoftLight,
            Self::Difference => tiny_skia::BlendMode::Difference,
            Self::Exclusion => tiny_skia::BlendMode::Exclusion,
            Self::Hue => tiny_skia::BlendMode::Hue,
            Self::Saturation => tiny_skia::BlendMode::Saturation,
            Self::Color => tiny_skia::BlendMode::Color,
            Self::Luminosity => tiny_skia::BlendMode::Luminosity,
        }
    }
}

/// Full graphics state for rendering.
#[derive(Debug, Clone)]
pub struct GraphicsState {
    pub ctm: Matrix,
    pub text: TextState,
    // Stroke/fill colors
    pub fill_color: Color,
    pub stroke_color: Color,
    pub fill_cs: ColorSpace,
    pub stroke_cs: ColorSpace,
    // Line drawing parameters
    pub line_width: f64,
    pub line_cap: LineCap,
    pub line_join: LineJoin,
    pub miter_limit: f64,
    pub dash_pattern: Vec<f64>,
    pub dash_phase: f64,
    // Transparency
    pub fill_alpha: f64,
    pub stroke_alpha: f64,
    pub blend_mode: PdfBlendMode,
    // Clipping path, as a mask; `None` is no clip
    pub clip: Option<SharedMask>,
    // Soft mask (from ExtGState /SMask)
    pub soft_mask: Option<SoftMask>,
    // Fill pattern (when color space is /Pattern)
    pub fill_pattern: Option<PatternSelection>,
    // Stroke pattern (when color space is /Pattern)
    pub stroke_pattern: Option<PatternSelection>,
    // Text matrices (only valid inside BT..ET)
    pub text_matrix: Matrix,
    pub text_line_matrix: Matrix,
}

impl Default for GraphicsState {
    fn default() -> Self {
        Self {
            ctm: Matrix::identity(),
            text: TextState::default(),
            fill_color: Color::gray(0.0),
            stroke_color: Color::gray(0.0),
            fill_cs: ColorSpace::DeviceGray,
            stroke_cs: ColorSpace::DeviceGray,
            line_width: 1.0,
            line_cap: LineCap::Butt,
            line_join: LineJoin::Miter,
            miter_limit: 10.0,
            dash_pattern: Vec::new(),
            dash_phase: 0.0,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            blend_mode: PdfBlendMode::Normal,
            clip: None,
            soft_mask: None,
            fill_pattern: None,
            stroke_pattern: None,
            text_matrix: Matrix::identity(),
            text_line_matrix: Matrix::identity(),
        }
    }
}

impl TextState {
    pub(crate) fn to_text_space(&self) -> Matrix {
        Matrix {
            a: self.font_size * self.horiz_scaling,
            b: 0.0,
            c: 0.0,
            d: self.font_size,
            e: 0.0,
            f: self.text_rise,
        }
    }

    /// Whether the text render mode paints nothing: mode 3, and mode 7 for a
    /// Type3 font, whose glyphs cannot add to the clip.
    pub(crate) fn is_invisible(&self, type3: bool) -> bool {
        self.render_mode == 3 || (type3 && self.render_mode == 7)
    }
}

impl GraphicsState {
    pub fn fill_color_rgba(&self) -> [u8; 4] {
        let rgb = self.fill_color.to_rgb(&self.fill_cs);
        [
            (rgb[0].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0) as u8,
            (self.fill_alpha.clamp(0.0, 1.0) * 255.0) as u8,
        ]
    }

    /// Makes strokes paint as fills do: in the fill colour, or its pattern,
    /// at the fill alpha.
    pub(crate) fn stroke_as_fill(&mut self) {
        self.stroke_color = self.fill_color.clone();
        self.stroke_cs = self.fill_cs.clone();
        self.stroke_pattern = self.fill_pattern.clone();
        self.stroke_alpha = self.fill_alpha;
    }

    pub fn stroke_color_rgba(&self) -> [u8; 4] {
        let rgb = self.stroke_color.to_rgb(&self.stroke_cs);
        [
            (rgb[0].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0) as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0) as u8,
            (self.stroke_alpha.clamp(0.0, 1.0) * 255.0) as u8,
        ]
    }
}

//! Type3 glyphs: the content stream (CharProc) each code of a font draws.

use std::sync::OnceLock;

use justpdf_core::PdfDocument;
use justpdf_core::content::{ContentOp, parse_content_stream};
use justpdf_core::font::type3::{DEFAULT_FONT_MATRIX, Type3Font, parse_type3_font};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};

use crate::graphics_state::{FontKey, GraphicsState, Matrix};
use crate::resources::Resources;

/// A Type3 font's glyphs, each read when it is first shown.
pub(crate) struct Type3Glyphs {
    /// `None` for a font without `/CharProcs`.
    font: Option<Type3Font>,
    font_matrix: Matrix,
    pub resources: Option<Resources>,
    glyphs: [OnceLock<Option<CharProc>>; 256],
}

/// One glyph's content stream.
pub(crate) struct CharProc {
    pub stream: IndirectRef,
    pub ops: Vec<ContentOp>,
    /// Whether `ops` describe a shape, as `d1` says, which paints in the text's
    /// fill colour; otherwise they paint in the colours they set.
    pub shape_only: bool,
}

impl Type3Glyphs {
    /// The glyphs of the Type3 font `key`, whose dictionary `dict` has its
    /// entries resolved.
    pub fn new(doc: &PdfDocument, dict: &PdfDict, key: &FontKey) -> Self {
        let font = parse_type3_font(dict);
        let [a, b, c, d, e, f] = font.as_ref().map_or(DEFAULT_FONT_MATRIX, |f| f.font_matrix);
        Self {
            font,
            font_matrix: Matrix { a, b, c, d, e, f },
            resources: Resources::resolve(doc, dict.get(b"Resources"), Some(key.clone().into())),
            glyphs: [const { OnceLock::new() }; 256],
        }
    }

    /// The glyph `code` draws; `None` when the font has no CharProc for it that
    /// can be read.
    pub fn glyph(&self, doc: &PdfDocument, code: u8) -> Option<&CharProc> {
        self.glyphs[usize::from(code)]
            .get_or_init(|| self.read(doc, code))
            .as_ref()
    }

    fn read(&self, doc: &PdfDocument, code: u8) -> Option<CharProc> {
        let stream = self.font.as_ref()?.resolve_char_proc(code)?.clone();
        let PdfObject::Stream { dict, data } = doc.resolve(&stream).ok()? else {
            return None;
        };
        let ops = parse_content_stream(&doc.decode_stream(&dict, &data).ok()?).ok()?;
        Some(CharProc {
            stream,
            shape_only: ops.iter().any(|op| op.operator_str() == "d1"),
            ops,
        })
    }

    /// Turns `state`, the text's, into the one `glyph` starts in at the
    /// current text position.
    pub fn start(&self, glyph: &CharProc, state: &mut GraphicsState) {
        let text = &state.text;
        let to_text_space = Matrix {
            a: text.font_size * text.horiz_scaling,
            b: 0.0,
            c: 0.0,
            d: text.font_size,
            e: 0.0,
            f: text.text_rise,
        };
        state.ctm = self
            .font_matrix
            .concat(&to_text_space)
            .concat(&state.text_matrix)
            .concat(&state.ctm);
        if glyph.shape_only {
            state.stroke_as_fill();
        }
    }
}

/// Whether `operator` sets a colour, which the description of a shape cannot
/// do.
pub(crate) fn sets_colour(operator: &str) -> bool {
    matches!(
        operator,
        "CS" | "cs" | "SC" | "SCN" | "sc" | "scn" | "G" | "g" | "RG" | "rg" | "K" | "k"
    )
}

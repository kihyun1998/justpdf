pub mod format;
mod gutter;
mod hyphens;
pub mod layout;
pub mod search;
mod search_text;
pub mod text_layout;

use std::cmp::Ordering;
#[cfg(test)]
use std::collections::HashMap;

#[cfg(test)]
use crate::content::Operand;
pub use crate::content::interpret::Matrix;
use crate::content::interpret::{
    ContentResources, ContentVisitor, DocResources, Glyph, GraphicsState, InterpretOptions,
    interpret,
};
#[cfg(test)]
use crate::content::interpret::{MapResources, ResolvedFont};
use crate::content::{ContentOp, parse_content_stream};
use crate::error::Result;
use crate::font::decode_text;
#[cfg(test)]
use crate::font::{Encoding, FontInfo};
use crate::object::PdfObject;
use crate::page::{PageInfo, Rect, collect_pages};
use crate::parser::PdfDocument;

// ---------------------------------------------------------------------------
// Extracted text output types
// ---------------------------------------------------------------------------

/// The direction a font's glyphs advance in, set by its CMap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritingMode {
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
}

impl WritingMode {
    fn along(self, x: f64, y: f64) -> f64 {
        match self {
            Self::Horizontal => x,
            Self::Vertical => -y,
        }
    }

    fn across(self, x: f64, y: f64) -> f64 {
        match self {
            Self::Horizontal => -y,
            Self::Vertical => -x,
        }
    }
}

/// A rectangle in user space: the box of a character or of a search hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextQuad {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl TextQuad {
    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// A single extracted character with its position.
#[derive(Debug, Clone)]
pub struct TextChar {
    /// The Unicode character(s) for this glyph.
    pub unicode: String,
    /// X position in user space (points from page origin).
    pub x: f64,
    /// Y position in user space.
    pub y: f64,
    /// Effective font size in user space.
    pub font_size: f64,
    /// Font name (resource name); empty for a font an ExtGState's `/Font`
    /// set through `gs`.
    pub font_name: String,
    /// The length, in user space, of the advance the font gives the character
    /// along its writing mode: rightwards in horizontal writing, down the page
    /// in vertical writing. It is never negative, and leaves out character
    /// and word spacing.
    pub width: f64,
    /// The writing mode of the character's font.
    pub writing_mode: WritingMode,
    /// The box around the character where it is drawn, in user space: as wide
    /// as the glyph and one font size high from its baseline, without the part
    /// below the baseline. Turned, slanted or mirrored text turns, slants or
    /// mirrors that rectangle, and the box is the upright one around it.
    pub quad: TextQuad,
}

#[cfg(test)]
fn upright_char(unicode: &str, x: f64, width: f64) -> TextChar {
    TextChar {
        unicode: unicode.into(),
        x,
        y: 720.0,
        font_size: 12.0,
        font_name: "F1".into(),
        width,
        writing_mode: WritingMode::Horizontal,
        quad: TextQuad {
            x0: x,
            y0: 720.0,
            x1: x + width,
            y1: 732.0,
        },
    }
}

/// A word: a sequence of characters of one writing mode not separated by
/// large gaps.
#[derive(Debug, Clone)]
pub struct TextWord {
    pub text: String,
    pub x: f64,
    pub y: f64,
    /// Length along the writing mode: a vertical word's height down the page.
    pub width: f64,
    pub font_size: f64,
    pub writing_mode: WritingMode,
}

/// A line of text: a sequence of words on roughly the same baseline, or, in
/// vertical writing, down one vertical column. Beside another column of body
/// text it ends at the gutter. `x` and `y` are the first word's.
#[derive(Debug, Clone)]
pub struct TextLine {
    pub text: String,
    pub words: Vec<TextWord>,
    pub x: f64,
    pub y: f64,
    pub writing_mode: WritingMode,
}

/// A block of text: a sequence of lines grouped spatially. In `text` a word
/// split by a hyphen at a line end is joined; `lines` are as drawn.
#[derive(Debug, Clone)]
pub struct TextBlock {
    pub text: String,
    pub lines: Vec<TextLine>,
}

/// Full text extraction result for a page.
#[derive(Debug, Clone)]
pub struct PageText {
    pub page_index: usize,
    pub chars: Vec<TextChar>,
    pub lines: Vec<TextLine>,
    pub blocks: Vec<TextBlock>,
}

impl PageText {
    /// Get plain text, joining blocks with blank lines.
    pub fn plain_text(&self) -> String {
        self.blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

// ---------------------------------------------------------------------------
// Characters from the shared content interpreter
// ---------------------------------------------------------------------------

/// Runs the shared content interpreter and turns its glyphs into characters.
struct TextInterpreter<R: ContentResources> {
    resources: R,
}

#[cfg(test)]
impl TextInterpreter<MapResources> {
    fn new(fonts: HashMap<Vec<u8>, ResolvedFont>) -> Self {
        let fonts = fonts
            .into_iter()
            .map(|(name, font)| (name, std::rc::Rc::new(font)))
            .collect();
        Self {
            resources: MapResources {
                fonts,
                ..MapResources::default()
            },
        }
    }
}

impl<R: ContentResources> TextInterpreter<R> {
    fn run(mut self, ops: &[ContentOp], options: &TextExtractOptions) -> Vec<TextChar> {
        let mut collector = CharCollector {
            chars: Vec::new(),
            include_hidden: options.include_hidden,
        };
        interpret(
            ops,
            &mut self.resources,
            Matrix::identity(),
            InterpretOptions { enter_forms: true },
            &mut collector,
        );
        collector.chars
    }
}

struct CharCollector {
    chars: Vec<TextChar>,
    include_hidden: bool,
}

impl ContentVisitor for CharCollector {
    fn glyph(&mut self, glyph: &Glyph<'_>, state: &GraphicsState) {
        if glyph.hidden && !self.include_hidden {
            return;
        }
        // Unicode: ToUnicode, then the font's encoding.
        let unicode = match glyph.font {
            Some(f) => {
                let decode = || match glyph.bytes {
                    [byte] => f.info.decode_simple_code(*byte),
                    bytes => decode_text(bytes, f.info.encoding),
                };
                match f.cmap.as_ref().and_then(|cmap| cmap.lookup(glyph.code)) {
                    Some(text) => text,
                    None => decode(),
                }
            }
            None => String::from_utf8_lossy(glyph.bytes).into_owned(),
        };
        if unicode.is_empty() {
            return;
        }

        let trm = &glyph.trm;
        let (x, y) = trm.transform_point(0.0, 0.0);
        let (writing_mode, scale) = if state.text.is_vertical() {
            (WritingMode::Vertical, trm.c.hypot(trm.d))
        } else {
            (WritingMode::Horizontal, trm.a.hypot(trm.b))
        };
        let drawn = Rect {
            llx: 0.0,
            lly: 0.0,
            urx: glyph.width / 1000.0,
            ury: 1.0,
        }
        .transformed_bounds([trm.a, trm.b, trm.c, trm.d, trm.e, trm.f]);
        self.chars.push(TextChar {
            unicode,
            x,
            y,
            font_size: trm.font_size_scale(),
            font_name: String::from_utf8_lossy(&state.text.font_name).into_owned(),
            width: glyph.advance.abs() / 1000.0 * scale,
            writing_mode,
            quad: TextQuad {
                x0: drawn.llx,
                y0: drawn.lly,
                x1: drawn.urx,
                y1: drawn.ury,
            },
        });
    }
}

// ---------------------------------------------------------------------------
// Word / line / block grouping
// ---------------------------------------------------------------------------

fn group_into_words(chars: &[TextChar]) -> Vec<TextWord> {
    let Some(first) = chars.first() else {
        return Vec::new();
    };

    let mut words: Vec<TextWord> = Vec::new();
    let mut word = empty_word_at(first);

    for (ch, boundary) in chars.iter().zip(boundaries(chars)) {
        if boundary.is_some() {
            words.push(std::mem::replace(&mut word, empty_word_at(ch)));
        }

        if ch.unicode == " " {
            if !word.text.is_empty() {
                let mut next = empty_word_at(ch);
                next.x += ch.width;
                words.push(std::mem::replace(&mut word, next));
            }
            continue;
        }

        let mode = ch.writing_mode;
        if mode == WritingMode::Vertical && word.text.is_empty() {
            word = empty_word_at(ch);
        }
        let word_end = mode.along(word.x, word.y) + word.width;
        let end = word_end.max(end_of(ch));
        if mode == WritingMode::Horizontal && !word.text.is_empty() {
            word.x = word.x.min(ch.x);
        }
        word.text.push_str(&ch.unicode);
        word.width = end - mode.along(word.x, word.y);
    }
    words.push(word);

    for word in &mut words {
        word.text = word.text.trim().to_string();
    }
    words.retain(|w| !w.text.is_empty());
    words
}

fn empty_word_at(ch: &TextChar) -> TextWord {
    TextWord {
        text: String::new(),
        x: ch.x,
        y: ch.y,
        width: 0.0,
        font_size: ch.font_size,
        writing_mode: ch.writing_mode,
    }
}

fn end_of(ch: &TextChar) -> f64 {
    ch.writing_mode.along(ch.x, ch.y) + ch.width
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Boundary {
    Word,
    Line,
}

fn boundaries(chars: &[TextChar]) -> Vec<Option<Boundary>> {
    let mut before: Option<(&TextChar, f64)> = None;
    let mut in_word = false;
    chars
        .iter()
        .map(|ch| {
            let boundary = before.and_then(|(prev, prev_end)| boundary(prev, prev_end, ch));
            in_word &= boundary.is_none();
            before = Some(match before {
                Some((prev, prev_end)) if in_word && is_nonspacing_mark(ch) => {
                    (prev, prev_end.max(end_of(ch)))
                }
                _ => (ch, end_of(ch)),
            });
            in_word = ch.unicode != " " && (in_word || !ch.unicode.is_empty());
            boundary
        })
        .collect()
}

fn boundary(prev: &TextChar, prev_end: f64, ch: &TextChar) -> Option<Boundary> {
    let mode = prev.writing_mode;
    let gap = mode.along(ch.x, ch.y) - prev_end;
    let offset = (mode.across(ch.x, ch.y) - mode.across(prev.x, prev.y)).abs();

    if ch.writing_mode != mode || offset > prev.font_size * LINE_OFFSET_EM {
        Some(Boundary::Line)
    } else {
        is_word_gap(prev, ch, gap / prev.font_size).then_some(Boundary::Word)
    }
}

const LINE_OFFSET_EM: f64 = 0.5;
const SPACE_GAP_EM: f64 = 0.15;
const WIDE_GAP_EM: f64 = 0.3;
const JUMP_BACK_EM: f64 = -0.8;

fn is_word_gap(prev: &TextChar, ch: &TextChar, gap_em: f64) -> bool {
    let beside_space = prev.unicode == " " || ch.unicode == " ";
    if prev.writing_mode == WritingMode::Vertical || beside_space {
        return gap_em.abs() > WIDE_GAP_EM;
    }

    let beside_mark = is_nonspacing_mark(prev) || is_nonspacing_mark(ch);
    let is_forward_gap = if mupdf_adds_space_after(prev) && !beside_mark {
        gap_em >= SPACE_GAP_EM
    } else {
        gap_em > WIDE_GAP_EM
    };
    is_forward_gap || gap_em <= JUMP_BACK_EM
}

fn mupdf_adds_space_after(ch: &TextChar) -> bool {
    ch.unicode.chars().next_back().is_some_and(
        |c| matches!(c, '\0'..'\u{700}' | '\u{2000}'..='\u{20CF}' | '\u{FB00}'..='\u{FB06}'),
    )
}

fn is_nonspacing_mark(ch: &TextChar) -> bool {
    ch.writing_mode == WritingMode::Horizontal && ch.unicode.chars().all(is_mark)
}

fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36F}'
        | '\u{483}'..='\u{487}'
        | '\u{591}'..='\u{5BD}'
        | '\u{5BF}'
        | '\u{5C1}'..='\u{5C2}'
        | '\u{5C4}'..='\u{5C5}'
        | '\u{5C7}'
        | '\u{610}'..='\u{61A}'
        | '\u{64B}'..='\u{65F}'
        | '\u{670}'
        | '\u{6D6}'..='\u{6DC}'
        | '\u{6DF}'..='\u{6E4}'
        | '\u{6E7}'..='\u{6E8}'
        | '\u{6EA}'..='\u{6ED}'
        | '\u{898}'..='\u{89F}'
        | '\u{8CA}'..='\u{8E1}'
        | '\u{8E3}'..='\u{8FF}'
        | '\u{1AB0}'..='\u{1ABD}'
        | '\u{1ABF}'..='\u{1ACE}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20DC}'
        | '\u{20E1}'
        | '\u{20E5}'..='\u{20F0}'
        | '\u{FB1E}'
        | '\u{FE20}'..='\u{FE2F}'
    )
}

fn group_into_lines(words: &[TextWord]) -> Vec<TextLine> {
    let (vertical, horizontal): (Vec<&TextWord>, Vec<&TextWord>) = words
        .iter()
        .partition(|w| w.writing_mode == WritingMode::Vertical);
    let mut lines = lines_of_one_mode(horizontal);
    lines.extend(lines_of_one_mode(vertical));
    lines
}

fn lines_of_one_mode(mut words: Vec<&TextWord>) -> Vec<TextLine> {
    let along = |w: &TextWord| w.writing_mode.along(w.x, w.y);
    let across = |w: &TextWord| w.writing_mode.across(w.x, w.y);
    words.sort_by(|a, b| {
        across(a)
            .partial_cmp(&across(b))
            .unwrap_or(Ordering::Equal)
            .then_with(|| along(a).partial_cmp(&along(b)).unwrap_or(Ordering::Equal))
    });

    let mut lines: Vec<TextLine> = Vec::new();
    let mut current: Vec<TextWord> = Vec::new();

    for word in words {
        if let Some(first) = current.first()
            && (across(word) - across(first)).abs() > word.font_size * 0.5
        {
            lines.push(build_line(std::mem::take(&mut current)));
        }
        current.push(word.clone());
    }
    if !current.is_empty() {
        lines.push(build_line(current));
    }

    lines
}

fn build_line(mut words: Vec<TextWord>) -> TextLine {
    let along = |w: &TextWord| w.writing_mode.along(w.x, w.y);
    words.sort_by(|a, b| along(a).partial_cmp(&along(b)).unwrap_or(Ordering::Equal));

    let text = words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    let x = words.first().map(|w| w.x).unwrap_or(0.0);
    let y = words.first().map(|w| w.y).unwrap_or(0.0);
    let writing_mode = words
        .first()
        .map_or(WritingMode::Horizontal, |w| w.writing_mode);

    TextLine {
        text,
        x,
        y,
        words,
        writing_mode,
    }
}

// ---------------------------------------------------------------------------
// Get content stream data for a page
// ---------------------------------------------------------------------------

fn get_page_content_data(doc: &PdfDocument, page: &PageInfo) -> Result<Vec<u8>> {
    let contents_obj = match &page.contents_ref {
        Some(obj) => obj.clone(),
        None => return Ok(Vec::new()),
    };

    match contents_obj {
        PdfObject::Reference(r) => {
            let obj = doc.resolve(&r)?;
            decode_content_obj(doc, &obj)
        }
        PdfObject::Array(arr) => {
            let mut combined = Vec::new();
            for item in &arr {
                let data = match item {
                    PdfObject::Reference(r) => {
                        let r = r.clone();
                        let obj = doc.resolve(&r)?;
                        decode_content_obj(doc, &obj)?
                    }
                    _ => Vec::new(),
                };
                if !combined.is_empty() {
                    combined.push(b' ');
                }
                combined.extend_from_slice(&data);
            }
            Ok(combined)
        }
        PdfObject::Stream { dict, data } => doc.decode_stream(&dict, &data),
        _ => Ok(Vec::new()),
    }
}

fn decode_content_obj(doc: &PdfDocument, obj: &PdfObject) -> Result<Vec<u8>> {
    match obj {
        PdfObject::Stream { dict, data } => doc.decode_stream(dict, data),
        _ => Ok(Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// What text extraction includes.
#[derive(Debug, Clone, Default)]
pub struct TextExtractOptions {
    /// Include text in optional content (layers) hidden under the document's
    /// default configuration. Off by default: hidden text is left out.
    pub include_hidden: bool,
}

/// Extract text from a single page, leaving out hidden optional content.
///
/// Text in the Form XObjects the page draws is included, each time one is
/// drawn, up to ten forms deep. Once the repeated drawings on the page add
/// up to 1,000,000, counting their operations, the strings and `TJ` array
/// elements they show and the bytes of those strings, further repeats are left
/// out without an error.
pub fn extract_page_text(doc: &PdfDocument, page: &PageInfo) -> Result<PageText> {
    extract_page_text_with_options(doc, page, &TextExtractOptions::default())
}

/// Extract text from a single page as `options` say.
pub fn extract_page_text_with_options(
    doc: &PdfDocument,
    page: &PageInfo,
    options: &TextExtractOptions,
) -> Result<PageText> {
    // Get content stream data
    let content_data = get_page_content_data(doc, page)?;

    if content_data.is_empty() {
        return Ok(PageText {
            page_index: page.index,
            chars: Vec::new(),
            lines: Vec::new(),
            blocks: Vec::new(),
        });
    }

    // Parse content stream
    let ops = parse_content_stream(&content_data)?;

    // Run text interpreter
    let resources = DocResources::page(doc, page.resources_ref.as_deref());
    let chars = TextInterpreter { resources }.run(&ops, options);

    // Group into structure
    let words = group_into_words(&chars);
    let lines = group_into_lines(&words);
    // Use advanced layout: column detection, reading order, dehyphenation
    let (lines, blocks) = layout::read_in_columns(lines);

    Ok(PageText {
        page_index: page.index,
        chars,
        lines,
        blocks,
    })
}

/// Extract text from all pages of a document, leaving out hidden optional
/// content.
pub fn extract_all_text(doc: &PdfDocument) -> Result<Vec<PageText>> {
    extract_all_text_with_options(doc, &TextExtractOptions::default())
}

/// Extract text from all pages of a document as `options` say.
pub fn extract_all_text_with_options(
    doc: &PdfDocument,
    options: &TextExtractOptions,
) -> Result<Vec<PageText>> {
    let pages = collect_pages(doc)?;
    let mut results = Vec::with_capacity(pages.len());

    for page in &pages {
        results.push(extract_page_text_with_options(doc, page, options)?);
    }

    Ok(results)
}

/// Extract plain text from a single page as a string.
pub fn extract_page_text_string(doc: &PdfDocument, page: &PageInfo) -> Result<String> {
    let page_text = extract_page_text(doc, page)?;
    Ok(page_text.plain_text())
}

/// Extract plain text from all pages, joining pages with blank lines.
pub fn extract_all_text_string(doc: &PdfDocument) -> Result<String> {
    let pages = extract_all_text(doc)?;
    let texts: Vec<String> = pages.iter().map(|p| p.plain_text()).collect();
    Ok(texts.join("\n\n"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::interpret::DEFAULT_GLYPH_BBOX;

    #[test]
    fn test_matrix_identity() {
        let m = Matrix::identity();
        let (x, y) = m.transform_point(10.0, 20.0);
        assert!((x - 10.0).abs() < 1e-10);
        assert!((y - 20.0).abs() < 1e-10);
    }

    #[test]
    fn test_matrix_translate() {
        let m = Matrix::translate(100.0, 200.0);
        let (x, y) = m.transform_point(0.0, 0.0);
        assert!((x - 100.0).abs() < 1e-10);
        assert!((y - 200.0).abs() < 1e-10);
    }

    #[test]
    fn test_matrix_concat() {
        let a = Matrix::translate(10.0, 20.0);
        let b = Matrix::translate(30.0, 40.0);
        let c = a.concat(&b);
        let (x, y) = c.transform_point(0.0, 0.0);
        assert!((x - 40.0).abs() < 1e-10);
        assert!((y - 60.0).abs() < 1e-10);
    }

    #[test]
    fn test_matrix_scale() {
        let m = Matrix {
            a: 2.0,
            b: 0.0,
            c: 0.0,
            d: 3.0,
            e: 0.0,
            f: 0.0,
        };
        let (x, y) = m.transform_point(10.0, 10.0);
        assert!((x - 20.0).abs() < 1e-10);
        assert!((y - 30.0).abs() < 1e-10);
    }

    #[test]
    fn test_interpreter_basic_text() {
        // Simulate: BT /F1 12 Tf 72 720 Td (Hello) Tj ET
        let ops = vec![
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Tf".to_vec(),
                operands: vec![Operand::Name(b"F1".to_vec()), Operand::Integer(12)],
            },
            ContentOp {
                operator: b"Td".to_vec(),
                operands: vec![Operand::Integer(72), Operand::Integer(720)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"Hello".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        // Create a simple font (no CMap, WinAnsi)
        let mut fonts = HashMap::new();
        fonts.insert(
            b"F1".to_vec(),
            ResolvedFont {
                info: FontInfo {
                    base_font: b"Helvetica".to_vec(),
                    subtype: b"Type1".to_vec(),
                    encoding: Encoding::WinAnsiEncoding,
                    differences: Vec::new(),
                    widths: crate::font::FontWidths::None {
                        default_width: 600.0,
                    },
                    to_unicode: None,
                    is_standard14: true,
                    descriptor: None,
                },
                cmap: None,
                encoding: None,
                vertical: None,
                bbox: DEFAULT_GLYPH_BBOX,
            },
        );

        let interpreter = TextInterpreter::new(fonts);
        let chars = interpreter.run(&ops, &TextExtractOptions::default());

        assert_eq!(chars.len(), 5);
        assert_eq!(chars[0].unicode, "H");
        assert_eq!(chars[1].unicode, "e");
        assert_eq!(chars[4].unicode, "o");
        // Position: first char at (72, 720), font size 12
        assert!((chars[0].x - 72.0).abs() < 0.01);
        assert!((chars[0].y - 720.0).abs() < 0.01);
    }

    #[test]
    fn test_interpreter_tj_array() {
        // BT /F1 12 Tf 0 0 Td [(H) -100 (i)] TJ ET
        let ops = vec![
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Tf".to_vec(),
                operands: vec![Operand::Name(b"F1".to_vec()), Operand::Integer(12)],
            },
            ContentOp {
                operator: b"TJ".to_vec(),
                operands: vec![Operand::Array(vec![
                    Operand::String(b"H".to_vec()),
                    Operand::Integer(-100),
                    Operand::String(b"i".to_vec()),
                ])],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        let mut fonts = HashMap::new();
        fonts.insert(
            b"F1".to_vec(),
            ResolvedFont {
                info: FontInfo {
                    base_font: b"Helvetica".to_vec(),
                    subtype: b"Type1".to_vec(),
                    encoding: Encoding::WinAnsiEncoding,
                    differences: Vec::new(),
                    widths: crate::font::FontWidths::None {
                        default_width: 500.0,
                    },
                    to_unicode: None,
                    is_standard14: true,
                    descriptor: None,
                },
                cmap: None,
                encoding: None,
                vertical: None,
                bbox: DEFAULT_GLYPH_BBOX,
            },
        );

        let interpreter = TextInterpreter::new(fonts);
        let chars = interpreter.run(&ops, &TextExtractOptions::default());

        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].unicode, "H");
        assert_eq!(chars[1].unicode, "i");
        // "i" should be displaced by the kerning value
        let h_advance = 500.0 / 1000.0 * 12.0; // 6.0
        let kern = 100.0 / 1000.0 * 12.0; // 1.2
        let expected_i_x = h_advance + kern;
        assert!((chars[1].x - expected_i_x).abs() < 0.01);
    }

    #[test]
    fn test_word_grouping() {
        let chars = vec![
            upright_char("H", 72.0, 7.0),
            upright_char("i", 79.0, 3.0),
            upright_char(" ", 82.0, 3.0),
            upright_char("A", 90.0, 7.0),
        ];

        let words = group_into_words(&chars);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hi");
        assert_eq!(words[1].text, "A");
    }

    #[test]
    fn test_line_grouping() {
        let words = vec![
            TextWord {
                text: "Hello".into(),
                x: 72.0,
                y: 720.0,
                width: 30.0,
                font_size: 12.0,
                writing_mode: WritingMode::Horizontal,
            },
            TextWord {
                text: "World".into(),
                x: 110.0,
                y: 720.0,
                width: 30.0,
                font_size: 12.0,
                writing_mode: WritingMode::Horizontal,
            },
            TextWord {
                text: "Next".into(),
                x: 72.0,
                y: 700.0,
                width: 24.0,
                font_size: 12.0,
                writing_mode: WritingMode::Horizontal,
            },
        ];

        let lines = group_into_lines(&words);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Hello World");
        assert_eq!(lines[1].text, "Next");
    }

    #[test]
    fn test_interpreter_multiline() {
        // BT /F1 12 Tf 72 720 Td (Line1) Tj 0 -14 Td (Line2) Tj ET
        let ops = vec![
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Tf".to_vec(),
                operands: vec![Operand::Name(b"F1".to_vec()), Operand::Integer(12)],
            },
            ContentOp {
                operator: b"Td".to_vec(),
                operands: vec![Operand::Integer(72), Operand::Integer(720)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"Line1".to_vec())],
            },
            ContentOp {
                operator: b"Td".to_vec(),
                operands: vec![Operand::Integer(0), Operand::Integer(-14)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"Line2".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        let mut fonts = HashMap::new();
        fonts.insert(
            b"F1".to_vec(),
            ResolvedFont {
                info: FontInfo {
                    base_font: b"Courier".to_vec(),
                    subtype: b"Type1".to_vec(),
                    encoding: Encoding::WinAnsiEncoding,
                    differences: Vec::new(),
                    widths: crate::font::FontWidths::None {
                        default_width: 600.0,
                    },
                    to_unicode: None,
                    is_standard14: true,
                    descriptor: None,
                },
                cmap: None,
                encoding: None,
                vertical: None,
                bbox: DEFAULT_GLYPH_BBOX,
            },
        );

        let interpreter = TextInterpreter::new(fonts);
        let chars = interpreter.run(&ops, &TextExtractOptions::default());

        assert_eq!(chars.len(), 10);
        // Line1 starts at y=720
        assert!((chars[0].y - 720.0).abs() < 0.01);
        // Line2 starts at y=706 (720 - 14)
        assert!((chars[5].y - 706.0).abs() < 0.01);

        let words = group_into_words(&chars);
        let lines = group_into_lines(&words);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "Line1");
        assert_eq!(lines[1].text, "Line2");
    }

    #[test]
    fn test_empty_chars() {
        let words = group_into_words(&[]);
        assert!(words.is_empty());
        let lines = group_into_lines(&[]);
        assert!(lines.is_empty());
        let blocks = layout::detect_columns_and_reorder(&[]);
        assert!(blocks.is_empty());
    }

    #[test]
    fn test_graphics_state_save_restore() {
        // q 2 0 0 2 0 0 cm BT /F1 12 Tf (A) Tj ET Q BT /F1 12 Tf (B) Tj ET
        let ops = vec![
            ContentOp {
                operator: b"q".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"cm".to_vec(),
                operands: vec![
                    Operand::Integer(2),
                    Operand::Integer(0),
                    Operand::Integer(0),
                    Operand::Integer(2),
                    Operand::Integer(0),
                    Operand::Integer(0),
                ],
            },
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Tf".to_vec(),
                operands: vec![Operand::Name(b"F1".to_vec()), Operand::Integer(12)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"A".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Q".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Tf".to_vec(),
                operands: vec![Operand::Name(b"F1".to_vec()), Operand::Integer(12)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"B".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        let mut fonts = HashMap::new();
        fonts.insert(
            b"F1".to_vec(),
            ResolvedFont {
                info: FontInfo {
                    base_font: b"Helvetica".to_vec(),
                    subtype: b"Type1".to_vec(),
                    encoding: Encoding::WinAnsiEncoding,
                    differences: Vec::new(),
                    widths: crate::font::FontWidths::None {
                        default_width: 600.0,
                    },
                    to_unicode: None,
                    is_standard14: true,
                    descriptor: None,
                },
                cmap: None,
                encoding: None,
                vertical: None,
                bbox: DEFAULT_GLYPH_BBOX,
            },
        );

        let interpreter = TextInterpreter::new(fonts);
        let chars = interpreter.run(&ops, &TextExtractOptions::default());

        assert_eq!(chars.len(), 2);
        assert_eq!(chars[0].unicode, "A");
        assert_eq!(chars[1].unicode, "B");
        // "A" should have scaled position (CTM = 2x)
        // "B" should have normal position (CTM restored to identity)
        // Both at origin since no Td, but font size differs due to CTM
        assert!((chars[0].font_size - 24.0).abs() < 0.01); // 12 * 2
        assert!((chars[1].font_size - 12.0).abs() < 0.01); // 12 * 1
    }
}

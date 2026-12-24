//! Text to the codes of a font a document already holds, such as a form's
//! `/DR` font: the inverse of how text extraction decodes that font's codes.

use std::collections::HashMap;

use ttf_parser::{Face, GlyphId, cff};

use super::encoding::built_in_characters;
use super::standard14::{standard14_ascent_descent, strip_subset_prefix};
use super::{
    EncodingCMap, FontInfo, ToUnicodeCMap, cff_cid_to_gid, cff_has_glyph, cff_simple_glyph,
    descendant_font, explicit_base_encoding, parse_font_info, resolve_font_entries,
    truetype_glyph_candidates, type0_encoding_cmap,
};
use crate::object::{IndirectRef, PdfDict, PdfObject};

/// The codes of one font, by the character each decodes to, with each
/// code's width and the font's ascent and descent.
#[derive(Debug, Clone)]
pub(crate) struct FontEncoder {
    codes: HashMap<char, (Vec<u8>, f64)>,
    ascent_descent: Option<(f64, f64)>,
}

impl FontEncoder {
    /// The encoder for the font dictionary `font`. `resolve` resolves
    /// references; `decode` returns a stream's decoded data.
    ///
    /// A character gets the code text extraction decodes to it: through the
    /// ToUnicode CMap, else (simple fonts) the `/Differences` glyph name or the
    /// base encoding. Where the font embeds a TrueType program (`FontFile2`), a
    /// code counts only if the glyph it draws is in the program. In a font the
    /// Symbol or ZapfDingbats substitute draws, a code also stands for each
    /// other character its built-in encoding gives it, and an ASCII character
    /// still without a code is the code of its own value, as text written for
    /// these fonts has it (`4` for ZapfDingbats' check mark).
    ///
    /// `None` when nothing can be encoded: a Type0 font without ToUnicode or
    /// with a named CMap other than `Identity-H`/`Identity-V`, or a subset font
    /// (`/BaseFont` with a `ABCDEF+` tag) whose program is not TrueType.
    pub(crate) fn new(
        font: &PdfDict,
        mut resolve: impl FnMut(&IndirectRef) -> Option<PdfObject>,
        mut decode: impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
    ) -> Option<FontEncoder> {
        let font = resolve_font_entries(font, &mut resolve);
        let info = parse_font_info(&font);
        let to_unicode = to_unicode(&font, &mut resolve, &mut decode);
        let subset = strip_subset_prefix(&info.base_font).len() < info.base_font.len();
        let mut codes = HashMap::new();
        let mut insert = |text: Option<String>, bytes: Vec<u8>, width: f64| {
            let mut chars = text.as_deref().unwrap_or("").chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                codes.entry(c).or_insert((bytes, width));
            }
        };
        let mut ascent_descent = ascent_descent(&info);

        if font.get_name(b"Subtype") == Some(b"Type0") {
            match direct(font.get(b"Encoding"), &mut resolve) {
                Some(PdfObject::Name(n)) if n != b"Identity-H" && n != b"Identity-V" => {
                    return None;
                }
                _ => {}
            }
            let to_unicode = to_unicode?;
            let cmap = type0_encoding_cmap(&font, &mut resolve, &mut decode);
            let descendant = descendant_font(&font, &mut resolve)
                .map(|d| resolve_font_entries(&d, &mut resolve))?;
            let cid_info = parse_font_info(&descendant);
            ascent_descent = ascent_descent.or_else(|| self::ascent_descent(&cid_info));
            let program = font_file2(&descendant, &mut resolve, &mut decode);
            let cff_program = match program {
                Some(_) => None,
                None => font_file3(&descendant, &mut resolve, &mut decode),
            };
            if subset && program.is_none() && cff_program.is_none() {
                return None;
            }
            let face = match &program {
                Some(data) => Some(Face::parse(data, 0).ok()?),
                None => None,
            };
            let cff_table = match &cff_program {
                Some(data) => Some(cff::Table::parse(data)?),
                None => None,
            };
            let cff_gids = cff_table.as_ref().and_then(cff_cid_to_gid);
            let cid_to_gid = cid_to_gid_map(&descendant, &mut resolve, &mut decode);
            for (code, text) in to_unicode.entries() {
                let Some(bytes) = code_bytes(&cmap, code) else {
                    continue;
                };
                let cid = cmap.next_code(&bytes).cid;
                if let Some(face) = &face {
                    let gid = match &cid_to_gid {
                        Some(map) => usize::try_from(cid)
                            .ok()
                            .and_then(|cid| cid.checked_mul(2))
                            .and_then(|at| map.get(at..at + 2))
                            .map_or(0, |b| u16::from_be_bytes([b[0], b[1]])),
                        None => u16::try_from(cid).unwrap_or(0),
                    };
                    if !has_glyph(face, gid) {
                        continue;
                    }
                }
                if let Some(table) = &cff_table {
                    let gid = match &cff_gids {
                        Some(map) => u16::try_from(cid)
                            .ok()
                            .and_then(|cid| map.get(&cid))
                            .copied(),
                        None => u16::try_from(cid).ok(),
                    };
                    if !gid.is_some_and(|gid| cff_has_glyph(table, GlyphId(gid))) {
                        continue;
                    }
                }
                insert(Some(text), bytes, cid_info.widths.get_width(cid));
            }
        } else {
            let program = font_file2(&font, &mut resolve, &mut decode);
            let cff_program = match program {
                Some(_) => None,
                None => font_file3(&font, &mut resolve, &mut decode),
            };
            if subset && program.is_none() && cff_program.is_none() {
                return None;
            }
            let face = match &program {
                Some(data) => Some(Face::parse(data, 0).ok()?),
                None => None,
            };
            let cff_table = match &cff_program {
                Some(data) => Some(cff::Table::parse(data)?),
                None => None,
            };
            let explicit_base = explicit_base_encoding(&font);
            let encoding = font.get(b"Encoding").map(|_| info.encoding);
            let symbolic = info.descriptor.as_ref().is_some_and(|d| d.is_symbolic());
            for code in 0..=255u8 {
                if let Some(face) = &face {
                    let candidates = truetype_glyph_candidates(
                        face,
                        code,
                        encoding,
                        &info.differences,
                        symbolic,
                    );
                    if !candidates.first().is_some_and(|g| has_glyph(face, g.0)) {
                        continue;
                    }
                }
                if let Some(table) = &cff_table
                    && !cff_simple_glyph(table, code, explicit_base, &info.differences)
                        .is_some_and(|g| cff_has_glyph(table, g))
                {
                    continue;
                }
                let text = to_unicode
                    .as_ref()
                    .and_then(|t| t.lookup(u32::from(code)))
                    .unwrap_or_else(|| info.decode_simple_code(code));
                insert(
                    Some(text),
                    vec![code],
                    info.widths.get_width(u32::from(code)),
                );
            }
            let built_in = built_in_characters(info.encoding);
            if !built_in.is_empty() {
                let ascii = (b' '..=b'~').map(|code| (char::from(code), code));
                for (c, code) in built_in.iter().copied().chain(ascii) {
                    let is_mapped = info.differences.iter().any(|(named, _)| *named == code)
                        || to_unicode
                            .as_ref()
                            .is_some_and(|t| t.lookup(u32::from(code)).is_some());
                    if !is_mapped {
                        let width = info.widths.get_width(u32::from(code));
                        insert(Some(c.to_string()), vec![code], width);
                    }
                }
            }
        }
        Some(FontEncoder {
            codes,
            ascent_descent,
        })
    }

    /// `text` in this font's codes, `None` when a character has none.
    pub(crate) fn encode(&self, text: &str) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for c in text.chars() {
            out.extend_from_slice(&self.codes.get(&c)?.0);
        }
        Some(out)
    }

    /// The summed width of `text`'s codes in 1/1000 text space units, `None`
    /// when a character has no code.
    pub(crate) fn width(&self, text: &str) -> Option<f64> {
        text.chars()
            .map(|c| self.codes.get(&c).map(|(_, w)| *w))
            .sum()
    }

    /// The font's ascent and the magnitude of its descent in 1/1000 units:
    /// the font descriptor's unless both are 0, else a Standard 14 font's
    /// AFM values; `None` when neither is known.
    pub(crate) fn ascent_descent(&self) -> Option<(f64, f64)> {
        self.ascent_descent
    }
}

/// The ascent and descent magnitude `info`'s descriptor gives (unless both
/// are 0), else its Standard 14 AFM values.
fn ascent_descent(info: &FontInfo) -> Option<(f64, f64)> {
    info.descriptor
        .as_ref()
        .filter(|d| d.ascent != 0.0 || d.descent != 0.0)
        .map(|d| (d.ascent, d.descent.abs()))
        .or_else(|| standard14_ascent_descent(&info.base_font))
}

/// `obj`, resolved when it is a reference.
fn direct(
    obj: Option<&PdfObject>,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
) -> Option<PdfObject> {
    match obj? {
        PdfObject::Reference(r) => resolve(r),
        other => Some(other.clone()),
    }
}

/// The decoded data of the stream `obj` is, or refers to.
fn stream_data(
    obj: Option<&PdfObject>,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
    decode: &mut impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    match direct(obj, resolve)? {
        PdfObject::Stream { dict, data } => decode(&dict, &data),
        _ => None,
    }
}

fn to_unicode(
    font: &PdfDict,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
    decode: &mut impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
) -> Option<ToUnicodeCMap> {
    stream_data(font.get(b"ToUnicode"), resolve, decode).map(|d| ToUnicodeCMap::parse(&d))
}

/// The `FontFile2` program of `font`'s descriptor.
fn font_file2(
    font: &PdfDict,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
    decode: &mut impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let descriptor = match direct(font.get(b"FontDescriptor"), resolve)? {
        PdfObject::Dict(d) => d,
        _ => return None,
    };
    stream_data(descriptor.get(b"FontFile2"), resolve, decode)
}

/// The decoded `/FontFile3` program of `font`'s descriptor.
fn font_file3(
    font: &PdfDict,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
    decode: &mut impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let descriptor = match direct(font.get(b"FontDescriptor"), resolve)? {
        PdfObject::Dict(d) => d,
        _ => return None,
    };
    stream_data(descriptor.get(b"FontFile3"), resolve, decode)
}

/// A CID font's `/CIDToGIDMap` stream data; `None` for `/Identity` or none.
fn cid_to_gid_map(
    cid_font: &PdfDict,
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
    decode: &mut impl FnMut(&PdfDict, &[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    stream_data(cid_font.get(b"CIDToGIDMap"), resolve, decode)
}

/// The bytes of `code` as `cmap` reads it: the length whose bytes are one
/// whole code of a codespace range.
fn code_bytes(cmap: &EncodingCMap, code: u32) -> Option<Vec<u8>> {
    (1..=4usize).find_map(|len| {
        if len < 4 && code >> (8 * len) != 0 {
            return None;
        }
        let bytes = code.to_be_bytes()[4 - len..].to_vec();
        cmap.is_whole_code(&bytes).then_some(bytes)
    })
}

/// Whether glyph `gid` is drawn from `face`: not `.notdef`, and with an
/// outline or an advance.
fn has_glyph(face: &Face, gid: u16) -> bool {
    let glyph = GlyphId(gid);
    gid != 0
        && gid < face.number_of_glyphs()
        && (face.glyph_bounding_box(glyph).is_some()
            || face.glyph_hor_advance(glyph).unwrap_or(0) > 0)
}

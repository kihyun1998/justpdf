mod agl;
pub mod cff;
pub mod cjk;
pub mod cmap;
mod encoding;
mod encoding_cmap;
mod handle;
pub mod opentype;
mod program;
pub mod recovery;
mod standard14;
mod standard14_tables;
pub mod subset;
pub mod type3;
mod vertical_metrics;

pub use cmap::ToUnicodeCMap;
pub(crate) use encoder::FontEncoder;
pub use encoding_cmap::{CMapCode, EncodingCMap, type0_encoding_cmap};
pub use handle::{Font, FontEmbedding};
pub(crate) use handle::{FontEntry, FontRegistry};
pub use program::{FontProgram, FontProgramData, font_hash};
mod builtin_encoding_tables;
mod encoder;
mod encoding_tables;
mod glyph_select;
#[cfg(test)]
pub(crate) mod test_font;
pub use encoding::{
    Encoding, decode_text, encode_winansi, glyph_name_to_unicode, parse_differences,
};
pub(crate) use encoding::{symbol_code, winansi_char, winansi_code, zapf_dingbats_code};
pub use glyph_select::{
    cff_cid_to_gid, cff_has_glyph, cff_simple_glyph, encoding_glyph_name, explicit_base_encoding,
    truetype_glyph_candidates,
};
pub use standard14::{is_standard14, standard14_ascent_descent, standard14_widths};
pub use vertical_metrics::{VerticalMetric, VerticalMetrics};

use crate::object::{IndirectRef, PdfDict, PdfObject};

/// Basic font information extracted from a PDF font dictionary.
#[derive(Debug, Clone)]
pub struct FontInfo {
    /// Font name (BaseFont).
    pub base_font: Vec<u8>,
    /// Font subtype: Type1, TrueType, Type0, Type3, etc.
    pub subtype: Vec<u8>,
    /// Encoding used by this font; for an encoding dictionary, its `/BaseEncoding`.
    /// `Symbol` or `ZapfDingbats` for a simple font with no embedded program that
    /// is drawn with the substitute of that name.
    pub encoding: Encoding,
    /// The encoding dictionary's `/Differences`: code and glyph name pairs that
    /// override `encoding`.
    pub differences: Vec<(u8, Vec<u8>)>,
    /// Glyph widths (indexed by char code), in 1/1000 text space units.
    pub widths: FontWidths,
    /// ToUnicode CMap data (raw, not parsed yet).
    pub to_unicode: Option<Vec<u8>>,
    /// Whether this is one of the Standard 14 fonts.
    pub is_standard14: bool,
    /// Font descriptor (PDF spec 7.6).
    pub descriptor: Option<FontDescriptor>,
}

/// Font descriptor containing font metrics and flags (PDF spec section 7.6).
#[derive(Debug, Clone)]
pub struct FontDescriptor {
    /// /FontName — the PostScript name of the font.
    pub font_name: Vec<u8>,
    /// /FontFamily — the font family name.
    pub font_family: Option<Vec<u8>>,
    /// /Flags — a collection of boolean attributes (see flag constants).
    pub flags: u32,
    /// /FontBBox — bounding box for all glyphs [llx lly urx ury].
    pub font_b_box: Option<[f64; 4]>,
    /// /ItalicAngle — angle in degrees counter-clockwise from vertical.
    pub italic_angle: f64,
    /// /Ascent — maximum height above the baseline.
    pub ascent: f64,
    /// /Descent — maximum depth below the baseline (typically negative).
    pub descent: f64,
    /// /CapHeight — top of flat capital letters.
    pub cap_height: Option<f64>,
    /// /XHeight — top of flat non-ascending lowercase letters.
    pub x_height: Option<f64>,
    /// /StemV — dominant vertical stem width.
    pub stem_v: f64,
    /// /StemH — dominant horizontal stem width.
    pub stem_h: Option<f64>,
    /// /AvgWidth — average glyph width.
    pub avg_width: Option<f64>,
    /// /MaxWidth — maximum glyph width.
    pub max_width: Option<f64>,
    /// /MissingWidth — width to use for undefined character codes.
    pub missing_width: Option<f64>,
    /// /Leading — desired spacing between lines of text.
    pub leading: Option<f64>,
    /// /FontFile — reference to embedded Type1 font program.
    pub font_file_ref: Option<IndirectRef>,
    /// /FontFile2 — reference to embedded TrueType font program.
    pub font_file2_ref: Option<IndirectRef>,
    /// /FontFile3 — reference to embedded CFF / OpenType font program.
    pub font_file3_ref: Option<IndirectRef>,
}

impl FontDescriptor {
    // Font flag constants (PDF spec Table 123).
    /// All glyphs have the same width.
    pub const FIXED_PITCH: u32 = 1;
    /// Glyphs have serifs.
    pub const SERIF: u32 = 1 << 1;
    /// Font uses a symbol character set.
    pub const SYMBOLIC: u32 = 1 << 2;
    /// Glyphs resemble cursive handwriting.
    pub const SCRIPT: u32 = 1 << 3;
    /// Font uses a standard (non-symbol) character set.
    pub const NONSYMBOLIC: u32 = 1 << 5;
    /// Glyphs have dominant slant.
    pub const ITALIC: u32 = 1 << 6;
    /// No lowercase letters; small letters rendered as small capitals.
    pub const ALL_CAP: u32 = 1 << 16;
    /// Lowercase letters rendered as smaller versions of uppercase.
    pub const SMALL_CAP: u32 = 1 << 17;
    /// Bold glyphs shall be painted with extra thickness at small sizes.
    pub const FORCE_BOLD: u32 = 1 << 18;

    /// Check whether the given flag bit is set.
    pub fn has_flag(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    /// Returns true if the font is fixed-pitch.
    pub fn is_fixed_pitch(&self) -> bool {
        self.has_flag(Self::FIXED_PITCH)
    }

    /// Returns true if the font is symbolic.
    pub fn is_symbolic(&self) -> bool {
        self.has_flag(Self::SYMBOLIC)
    }

    /// Returns true if the font is italic.
    pub fn is_italic(&self) -> bool {
        self.has_flag(Self::ITALIC)
    }
}

/// Font glyph widths.
#[derive(Debug, Clone)]
pub enum FontWidths {
    /// Simple font: /FirstChar, /LastChar, /Widths array.
    Simple {
        first_char: u32,
        widths: Vec<f64>,
        default_width: f64,
    },
    /// CID font: /W entries and /DW.
    CID {
        default_width: f64,
        w_entries: Vec<CIDWidthEntry>,
    },
    /// No width info — use default.
    None { default_width: f64 },
}

#[derive(Debug, Clone)]
pub enum CIDWidthEntry {
    /// CID range: first_cid, last_cid, width.
    Range { first: u32, last: u32, width: f64 },
    /// CID list: first_cid, [w1, w2, ...].
    List { first: u32, widths: Vec<f64> },
}

impl FontWidths {
    /// Whether `char_code` takes the default of a `Simple` list that leaves it
    /// out.
    pub(crate) fn leaves_out(&self, char_code: u32) -> bool {
        match self {
            Self::Simple {
                first_char, widths, ..
            } => listed_width(*first_char, widths, char_code).is_none(),
            Self::CID { .. } | Self::None { .. } => false,
        }
    }

    /// Get width for a character code, in 1/1000 text space units.
    pub fn get_width(&self, char_code: u32) -> f64 {
        match self {
            Self::Simple {
                first_char,
                widths,
                default_width,
            } => listed_width(*first_char, widths, char_code).unwrap_or(*default_width),
            Self::CID {
                default_width,
                w_entries,
            } => {
                for entry in w_entries {
                    match entry {
                        CIDWidthEntry::Range { first, last, width } => {
                            if char_code >= *first && char_code <= *last {
                                return *width;
                            }
                        }
                        CIDWidthEntry::List { first, widths } => {
                            if char_code >= *first {
                                let idx = (char_code - first) as usize;
                                if let Some(w) = widths.get(idx) {
                                    return *w;
                                }
                            }
                        }
                    }
                }
                *default_width
            }
            Self::None { default_width } => *default_width,
        }
    }
}

fn listed_width(first_char: u32, widths: &[f64], char_code: u32) -> Option<f64> {
    let index = char_code.checked_sub(first_char)?;
    widths.get(index as usize).copied()
}

/// Parse basic font info from a font dictionary. An indirect entry reads as
/// absent; [`resolve_font_entries`] resolves `/Widths`, `/FirstChar`,
/// `/LastChar`, `/Encoding`, `/FontDescriptor`, `/FontMatrix`, `/W` and
/// `/DW` beforehand. A Type3 font's `/Widths` go through its `/FontMatrix`.
pub fn parse_font_info(dict: &PdfDict) -> FontInfo {
    let base_font = base_font_name(dict).to_vec();

    let subtype = dict
        .get(b"Subtype")
        .and_then(|o| o.as_name())
        .unwrap_or(b"Type1")
        .to_vec();

    let is_std14 = is_standard14(&base_font);

    let (encoding, differences) = parse_encoding(dict);
    let widths = if subtype == b"CIDFontType0" || subtype == b"CIDFontType2" {
        parse_cid_widths(dict)
    } else {
        parse_widths(dict, &differences)
    };

    let descriptor = dict
        .get_dict(b"FontDescriptor")
        .and_then(parse_font_descriptor);

    FontInfo {
        base_font,
        subtype,
        encoding,
        differences,
        widths,
        to_unicode: None, // Resolved later by the document
        is_standard14: is_std14,
        descriptor,
    }
}

fn base_font_name(dict: &PdfDict) -> &[u8] {
    dict.get_name(b"BaseFont").unwrap_or(b"Unknown")
}

/// A copy of the font dictionary `dict` whose indirect `/Widths`,
/// `/FontMatrix` and `/FontBBox` (and each indirect element of those arrays),
/// `/FirstChar`, `/LastChar`, `/Encoding` (and the `/BaseEncoding` and
/// `/Differences` inside it, with the elements of the latter), `/CharProcs`,
/// `/FontDescriptor` (and the `/MissingWidth` inside it), and a CID font's `/W`
/// and `/W2` (with the arrays and values inside them), `/DW`, `/DW2` (with its
/// elements) and `/CIDSystemInfo` (and the `/Registry` and `/Ordering` inside
/// it) are replaced by what `resolve` returns for them.
/// A reference `resolve` returns `None` for is left as it is.
pub fn resolve_font_entries(
    dict: &PdfDict,
    mut resolve: impl FnMut(&IndirectRef) -> Option<PdfObject>,
) -> PdfDict {
    let mut resolved = dict.clone();
    resolve_values(
        &mut resolved,
        &[
            b"Widths",
            b"FontMatrix",
            b"FontBBox",
            b"FirstChar",
            b"LastChar",
            b"Encoding",
            b"CharProcs",
            b"W",
            b"DW",
            b"W2",
            b"DW2",
            b"CIDSystemInfo",
            b"FontDescriptor",
        ],
        &mut resolve,
    );
    if let Some(PdfObject::Dict(system_info)) = resolved.get(b"CIDSystemInfo") {
        let mut system_info = system_info.clone();
        resolve_values(&mut system_info, &[b"Registry", b"Ordering"], &mut resolve);
        resolved.insert(b"CIDSystemInfo".to_vec(), PdfObject::Dict(system_info));
    }
    if let Some(PdfObject::Dict(descriptor)) = resolved.get(b"FontDescriptor") {
        let mut descriptor = descriptor.clone();
        resolve_values(&mut descriptor, &[b"MissingWidth"], &mut resolve);
        resolved.insert(b"FontDescriptor".to_vec(), PdfObject::Dict(descriptor));
    }
    if let Some(PdfObject::Dict(encoding)) = resolved.get(b"Encoding") {
        let mut encoding = encoding.clone();
        resolve_values(
            &mut encoding,
            &[b"BaseEncoding", b"Differences"],
            &mut resolve,
        );
        if let Some(PdfObject::Array(values)) = encoding.get(b"Differences") {
            let values = resolve_elements(values, &mut resolve);
            encoding.insert(b"Differences".to_vec(), PdfObject::Array(values));
        }
        resolved.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
    }
    for key in [&b"Widths"[..], b"FontMatrix", b"FontBBox", b"DW2"] {
        if let Some(PdfObject::Array(values)) = resolved.get(key) {
            let values = resolve_elements(values, &mut resolve);
            resolved.insert(key.to_vec(), PdfObject::Array(values));
        }
    }
    for key in [&b"W"[..], b"W2"] {
        if let Some(PdfObject::Array(entries)) = resolved.get(key) {
            let entries = resolve_elements(entries, &mut resolve)
                .into_iter()
                .map(|o| match o {
                    PdfObject::Array(list) => {
                        PdfObject::Array(resolve_elements(&list, &mut resolve))
                    }
                    other => other,
                })
                .collect();
            resolved.insert(key.to_vec(), PdfObject::Array(entries));
        }
    }
    resolved
}

fn resolve_values(
    dict: &mut PdfDict,
    keys: &[&[u8]],
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
) {
    for key in keys {
        if let Some(PdfObject::Reference(r)) = dict.get(key)
            && let Some(value) = resolve(r)
        {
            dict.insert(key.to_vec(), value);
        }
    }
}

fn resolve_elements(
    array: &[PdfObject],
    resolve: &mut impl FnMut(&IndirectRef) -> Option<PdfObject>,
) -> Vec<PdfObject> {
    array
        .iter()
        .map(|o| match o {
            PdfObject::Reference(r) => resolve(r).unwrap_or_else(|| o.clone()),
            other => other.clone(),
        })
        .collect()
}

/// The descendant CID font of the Type0 font dictionary `dict`: the first
/// element of `/DescendantFonts`, each resolved through `resolve` when it is
/// a reference. `None` when that is not a dictionary.
pub fn descendant_font(
    dict: &PdfDict,
    mut resolve: impl FnMut(&IndirectRef) -> Option<PdfObject>,
) -> Option<PdfDict> {
    let mut direct = |o: &PdfObject| match o {
        PdfObject::Reference(r) => resolve(r),
        other => Some(other.clone()),
    };
    let PdfObject::Array(descendants) = direct(dict.get(b"DescendantFonts")?)? else {
        return None;
    };
    match direct(descendants.first()?)? {
        PdfObject::Dict(d) => Some(d),
        _ => None,
    }
}

/// Parse a font descriptor dictionary (PDF spec section 7.6).
///
/// Returns `None` if the dictionary lacks the required `/FontName` entry.
pub fn parse_font_descriptor(dict: &PdfDict) -> Option<FontDescriptor> {
    let font_name = dict
        .get(b"FontName")
        .and_then(|o| o.as_name())
        .map(|n| n.to_vec())?;

    let font_family = dict.get(b"FontFamily").and_then(|o| match o {
        PdfObject::String(s) => Some(s.clone()),
        _ => o.as_name().map(|n| n.to_vec()),
    });

    let flags = dict.get_i64(b"Flags").unwrap_or(0) as u32;
    let italic_angle = dict.get_f64(b"ItalicAngle").unwrap_or(0.0);
    let ascent = dict.get_f64(b"Ascent").unwrap_or(0.0);
    let descent = dict.get_f64(b"Descent").unwrap_or(0.0);
    let stem_v = dict.get_f64(b"StemV").unwrap_or(0.0);

    let font_b_box = dict.get_array(b"FontBBox").and_then(|arr| {
        if arr.len() == 4 {
            Some([
                arr[0].as_f64().unwrap_or(0.0),
                arr[1].as_f64().unwrap_or(0.0),
                arr[2].as_f64().unwrap_or(0.0),
                arr[3].as_f64().unwrap_or(0.0),
            ])
        } else {
            None
        }
    });

    let cap_height = dict.get_f64(b"CapHeight");
    let x_height = dict.get_f64(b"XHeight");
    let stem_h = dict.get_f64(b"StemH");
    let avg_width = dict.get_f64(b"AvgWidth");
    let max_width = dict.get_f64(b"MaxWidth");
    let missing_width = dict.get_f64(b"MissingWidth");
    let leading = dict.get_f64(b"Leading");

    let font_file_ref = dict.get_ref(b"FontFile").cloned();
    let font_file2_ref = dict.get_ref(b"FontFile2").cloned();
    let font_file3_ref = dict.get_ref(b"FontFile3").cloned();

    Some(FontDescriptor {
        font_name,
        font_family,
        flags,
        font_b_box,
        italic_angle,
        ascent,
        descent,
        cap_height,
        x_height,
        stem_v,
        stem_h,
        avg_width,
        max_width,
        missing_width,
        leading,
        font_file_ref,
        font_file2_ref,
        font_file3_ref,
    })
}

/// The base encoding and `/Differences` of a font's `/Encoding`, a name or an
/// encoding dictionary; the base is the built-in encoding, whatever
/// `/Encoding` names, of a font the Symbol or ZapfDingbats substitute draws.
/// An indirect `/Encoding` must be resolved by the caller.
fn parse_encoding(dict: &PdfDict) -> (Encoding, Vec<(u8, Vec<u8>)>) {
    let (base, differences) = match dict.get(b"Encoding") {
        Some(PdfObject::Name(name)) => (Encoding::from_name(name), Vec::new()),
        Some(PdfObject::Dict(enc)) => {
            let base = enc
                .get_name(b"BaseEncoding")
                .map(Encoding::from_name)
                .unwrap_or(Encoding::StandardEncoding);
            let differences = enc
                .get_array(b"Differences")
                .map(parse_differences)
                .unwrap_or_default();
            (base, differences)
        }
        _ => (Encoding::StandardEncoding, Vec::new()),
    };
    (
        recovery::built_in_encoding(dict).unwrap_or(base),
        differences,
    )
}

impl FontInfo {
    /// The text of a one-byte code of a simple font, without ToUnicode:
    /// a `/Differences` glyph name through the Adobe Glyph List (and first, in
    /// ZapfDingbats' built-in encoding, that font's names), else the base encoding.
    pub fn decode_simple_code(&self, code: u8) -> String {
        match self.differences.iter().rev().find(|(c, _)| *c == code) {
            Some((_, name)) => encoding::glyph_name_text(name, self.encoding).unwrap_or_default(),
            None => decode_text(&[code], self.encoding),
        }
    }
}

/// A CID font's widths: `/W` in both forms (`c [w1 w2 …]` and
/// `c_first c_last w`) and `/DW`, 1000 when absent. A non-number in a
/// `c [w1 w2 …]` list is 0 wide.
fn parse_cid_widths(dict: &PdfDict) -> FontWidths {
    let default_width = dict.get_f64(b"DW").unwrap_or(1000.0);
    let w = dict.get_array(b"W").unwrap_or(&[]);
    let mut w_entries = Vec::new();
    let mut i = 0;
    while i + 1 < w.len() {
        let Some(first) = w[i].as_i64() else {
            i += 1;
            continue;
        };
        let first = first as u32;
        match &w[i + 1] {
            PdfObject::Array(list) => {
                let widths = list.iter().map(|o| o.as_f64().unwrap_or(0.0)).collect();
                w_entries.push(CIDWidthEntry::List { first, widths });
                i += 2;
            }
            last => {
                let (Some(last), Some(width)) =
                    (last.as_i64(), w.get(i + 2).and_then(PdfObject::as_f64))
                else {
                    break;
                };
                w_entries.push(CIDWidthEntry::Range {
                    first,
                    last: last as u32,
                    width,
                });
                i += 3;
            }
        }
    }
    FontWidths::CID {
        default_width,
        w_entries,
    }
}

fn parse_widths(dict: &PdfDict, differences: &[(u8, Vec<u8>)]) -> FontWidths {
    if let Some(widths) = dict.get_array(b"Widths") {
        let first_char = dict.get_i64(b"FirstChar").unwrap_or(0);
        let len = dict
            .get_i64(b"LastChar")
            .and_then(|last| usize::try_from(last.checked_sub(first_char)?).ok())
            .map_or(widths.len(), |last_index| last_index.saturating_add(1));
        let (scale, default_width) = if dict.get_name(b"Subtype") == Some(b"Type3") {
            (type3::width_scale(dict), 0.0)
        } else {
            (1.0, width_outside_widths(dict))
        };
        return FontWidths::Simple {
            first_char: first_char as u32,
            widths: widths
                .iter()
                .take(len)
                .map(|o| o.as_f64().unwrap_or(0.0) * scale)
                .collect(),
            default_width,
        };
    }

    let afm_font = standard14::standard14_font(base_font_name(dict))
        .or_else(|| standard14::standard14_font(recovery::substitute_for(dict)?));
    if let Some(font) = afm_font {
        return FontWidths::Simple {
            first_char: 0,
            widths: standard14::encoded_standard14_widths(
                font,
                explicit_base_encoding(dict),
                differences,
            ),
            default_width: 600.0,
        };
    }

    FontWidths::None {
        default_width: 1000.0,
    }
}

/// The width of the codes the `/Widths` of a Type1 or TrueType font leave
/// out: the descriptor's `/MissingWidth`, else 600 in the Courier family and 0
/// in any other font.
fn width_outside_widths(dict: &PdfDict) -> f64 {
    let missing_width = dict
        .get_dict(b"FontDescriptor")
        .and_then(|descriptor| descriptor.get_f64(b"MissingWidth"));
    match missing_width {
        Some(width) => width,
        None if standard14::strip_subset_prefix(base_font_name(dict)).starts_with(b"Courier") => {
            600.0
        }
        None => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_widths() {
        let widths = FontWidths::Simple {
            first_char: 32,
            widths: vec![250.0, 333.0, 408.0],
            default_width: 0.0,
        };
        assert_eq!(widths.get_width(32), 250.0);
        assert_eq!(widths.get_width(33), 333.0);
        assert_eq!(widths.get_width(34), 408.0);
        assert_eq!(widths.get_width(35), 0.0); // default
        assert_eq!(widths.get_width(0), 0.0); // below first_char
    }

    #[test]
    fn only_a_simple_font_takes_the_built_in_encoding_of_a_symbol_substitute() {
        for (subtype, encoding) in [
            (&b"TrueType"[..], Encoding::Symbol),
            (b"CIDFontType0", Encoding::StandardEncoding),
            (b"CIDFontType2", Encoding::StandardEncoding),
            (b"Type0", Encoding::StandardEncoding),
            (b"Type3", Encoding::StandardEncoding),
        ] {
            let mut dict = PdfDict::new();
            dict.insert(b"Subtype".to_vec(), PdfObject::Name(subtype.to_vec()));
            dict.insert(b"BaseFont".to_vec(), PdfObject::Name(b"Symbol".to_vec()));
            assert_eq!(parse_font_info(&dict).encoding, encoding, "{subtype:?}");
        }
    }

    #[test]
    fn test_cid_widths() {
        let widths = FontWidths::CID {
            default_width: 1000.0,
            w_entries: vec![
                CIDWidthEntry::Range {
                    first: 1,
                    last: 10,
                    width: 500.0,
                },
                CIDWidthEntry::List {
                    first: 20,
                    widths: vec![600.0, 700.0, 800.0],
                },
            ],
        };
        assert_eq!(widths.get_width(5), 500.0);
        assert_eq!(widths.get_width(20), 600.0);
        assert_eq!(widths.get_width(21), 700.0);
        assert_eq!(widths.get_width(99), 1000.0); // default
    }

    #[test]
    fn test_parse_font_info_standard14() {
        let mut dict = PdfDict::new();
        dict.insert(b"Type".to_vec(), PdfObject::Name(b"Font".to_vec()));
        dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"Type1".to_vec()));
        dict.insert(b"BaseFont".to_vec(), PdfObject::Name(b"Helvetica".to_vec()));
        dict.insert(
            b"Encoding".to_vec(),
            PdfObject::Name(b"WinAnsiEncoding".to_vec()),
        );

        let info = parse_font_info(&dict);
        assert_eq!(info.base_font, b"Helvetica");
        assert!(info.is_standard14);
        assert_eq!(info.encoding, Encoding::WinAnsiEncoding);
        assert!(info.descriptor.is_none());
    }

    #[test]
    fn test_parse_font_descriptor_full() {
        let mut desc = PdfDict::new();
        desc.insert(b"FontName".to_vec(), PdfObject::Name(b"ArialMT".to_vec()));
        desc.insert(b"FontFamily".to_vec(), PdfObject::String(b"Arial".to_vec()));
        desc.insert(b"Flags".to_vec(), PdfObject::Integer(32)); // NONSYMBOLIC
        desc.insert(
            b"FontBBox".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(-665),
                PdfObject::Integer(-210),
                PdfObject::Integer(2000),
                PdfObject::Integer(728),
            ]),
        );
        desc.insert(b"ItalicAngle".to_vec(), PdfObject::Integer(0));
        desc.insert(b"Ascent".to_vec(), PdfObject::Integer(905));
        desc.insert(b"Descent".to_vec(), PdfObject::Integer(-212));
        desc.insert(b"CapHeight".to_vec(), PdfObject::Integer(728));
        desc.insert(b"XHeight".to_vec(), PdfObject::Integer(517));
        desc.insert(b"StemV".to_vec(), PdfObject::Integer(88));
        desc.insert(b"StemH".to_vec(), PdfObject::Integer(76));
        desc.insert(b"AvgWidth".to_vec(), PdfObject::Integer(441));
        desc.insert(b"MaxWidth".to_vec(), PdfObject::Integer(2000));
        desc.insert(b"MissingWidth".to_vec(), PdfObject::Integer(250));
        desc.insert(b"Leading".to_vec(), PdfObject::Integer(33));
        desc.insert(
            b"FontFile2".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 42,
                gen_num: 0,
            }),
        );

        let fd = parse_font_descriptor(&desc).expect("should parse");
        assert_eq!(fd.font_name, b"ArialMT");
        assert_eq!(fd.font_family.as_deref(), Some(b"Arial".as_slice()));
        assert_eq!(fd.flags, 32);
        assert!(fd.has_flag(FontDescriptor::NONSYMBOLIC));
        assert!(!fd.has_flag(FontDescriptor::SYMBOLIC));
        assert!(!fd.is_italic());
        assert!(!fd.is_fixed_pitch());
        assert!(!fd.is_symbolic());

        let bbox = fd.font_b_box.expect("should have bbox");
        assert_eq!(bbox, [-665.0, -210.0, 2000.0, 728.0]);

        assert_eq!(fd.italic_angle, 0.0);
        assert_eq!(fd.ascent, 905.0);
        assert_eq!(fd.descent, -212.0);
        assert_eq!(fd.cap_height, Some(728.0));
        assert_eq!(fd.x_height, Some(517.0));
        assert_eq!(fd.stem_v, 88.0);
        assert_eq!(fd.stem_h, Some(76.0));
        assert_eq!(fd.avg_width, Some(441.0));
        assert_eq!(fd.max_width, Some(2000.0));
        assert_eq!(fd.missing_width, Some(250.0));
        assert_eq!(fd.leading, Some(33.0));

        assert!(fd.font_file_ref.is_none());
        let ff2 = fd.font_file2_ref.as_ref().expect("should have FontFile2");
        assert_eq!(ff2.obj_num, 42);
        assert_eq!(ff2.gen_num, 0);
        assert!(fd.font_file3_ref.is_none());
    }

    #[test]
    fn test_parse_font_descriptor_minimal() {
        let mut desc = PdfDict::new();
        desc.insert(b"FontName".to_vec(), PdfObject::Name(b"MyFont".to_vec()));

        let fd = parse_font_descriptor(&desc).expect("should parse minimal");
        assert_eq!(fd.font_name, b"MyFont");
        assert_eq!(fd.flags, 0);
        assert_eq!(fd.italic_angle, 0.0);
        assert_eq!(fd.ascent, 0.0);
        assert_eq!(fd.descent, 0.0);
        assert_eq!(fd.stem_v, 0.0);
        assert!(fd.font_family.is_none());
        assert!(fd.font_b_box.is_none());
        assert!(fd.cap_height.is_none());
        assert!(fd.x_height.is_none());
        assert!(fd.stem_h.is_none());
        assert!(fd.avg_width.is_none());
        assert!(fd.max_width.is_none());
        assert!(fd.missing_width.is_none());
        assert!(fd.leading.is_none());
        assert!(fd.font_file_ref.is_none());
        assert!(fd.font_file2_ref.is_none());
        assert!(fd.font_file3_ref.is_none());
    }

    #[test]
    fn test_parse_font_descriptor_missing_font_name() {
        let mut desc = PdfDict::new();
        desc.insert(b"Flags".to_vec(), PdfObject::Integer(32));
        desc.insert(b"Ascent".to_vec(), PdfObject::Integer(800));

        assert!(parse_font_descriptor(&desc).is_none());
    }

    #[test]
    fn test_font_descriptor_flags() {
        let fd = FontDescriptor {
            font_name: b"TestFont".to_vec(),
            font_family: None,
            flags: FontDescriptor::FIXED_PITCH
                | FontDescriptor::SERIF
                | FontDescriptor::ITALIC
                | FontDescriptor::FORCE_BOLD,
            font_b_box: None,
            italic_angle: -12.0,
            ascent: 800.0,
            descent: -200.0,
            cap_height: None,
            x_height: None,
            stem_v: 80.0,
            stem_h: None,
            avg_width: None,
            max_width: None,
            missing_width: None,
            leading: None,
            font_file_ref: None,
            font_file2_ref: None,
            font_file3_ref: None,
        };

        assert!(fd.is_fixed_pitch());
        assert!(fd.has_flag(FontDescriptor::SERIF));
        assert!(fd.is_italic());
        assert!(fd.has_flag(FontDescriptor::FORCE_BOLD));
        assert!(!fd.is_symbolic());
        assert!(!fd.has_flag(FontDescriptor::NONSYMBOLIC));
        assert!(!fd.has_flag(FontDescriptor::SCRIPT));
        assert!(!fd.has_flag(FontDescriptor::ALL_CAP));
        assert!(!fd.has_flag(FontDescriptor::SMALL_CAP));
    }

    #[test]
    fn test_parse_font_descriptor_bbox_wrong_length() {
        let mut desc = PdfDict::new();
        desc.insert(b"FontName".to_vec(), PdfObject::Name(b"Test".to_vec()));
        desc.insert(
            b"FontBBox".to_vec(),
            PdfObject::Array(vec![PdfObject::Integer(0), PdfObject::Integer(0)]),
        );

        let fd = parse_font_descriptor(&desc).expect("should parse");
        assert!(fd.font_b_box.is_none());
    }

    #[test]
    fn test_parse_font_info_with_descriptor() {
        let mut desc_dict = PdfDict::new();
        desc_dict.insert(
            b"FontName".to_vec(),
            PdfObject::Name(b"TimesNewRomanPSMT".to_vec()),
        );
        desc_dict.insert(b"Flags".to_vec(), PdfObject::Integer(34)); // SERIF | NONSYMBOLIC
        desc_dict.insert(b"Ascent".to_vec(), PdfObject::Integer(891));
        desc_dict.insert(b"Descent".to_vec(), PdfObject::Integer(-216));
        desc_dict.insert(b"StemV".to_vec(), PdfObject::Integer(82));
        desc_dict.insert(b"ItalicAngle".to_vec(), PdfObject::Integer(0));
        desc_dict.insert(b"CapHeight".to_vec(), PdfObject::Integer(662));
        desc_dict.insert(
            b"FontFile2".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 100,
                gen_num: 0,
            }),
        );

        let mut font_dict = PdfDict::new();
        font_dict.insert(b"Type".to_vec(), PdfObject::Name(b"Font".to_vec()));
        font_dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"TrueType".to_vec()));
        font_dict.insert(
            b"BaseFont".to_vec(),
            PdfObject::Name(b"TimesNewRomanPSMT".to_vec()),
        );
        font_dict.insert(
            b"Encoding".to_vec(),
            PdfObject::Name(b"WinAnsiEncoding".to_vec()),
        );
        font_dict.insert(b"FontDescriptor".to_vec(), PdfObject::Dict(desc_dict));

        let info = parse_font_info(&font_dict);
        assert_eq!(info.base_font, b"TimesNewRomanPSMT");
        assert_eq!(info.subtype, b"TrueType");

        let fd = info.descriptor.expect("should have descriptor");
        assert_eq!(fd.font_name, b"TimesNewRomanPSMT");
        assert_eq!(fd.flags, 34);
        assert!(fd.has_flag(FontDescriptor::SERIF));
        assert!(fd.has_flag(FontDescriptor::NONSYMBOLIC));
        assert_eq!(fd.ascent, 891.0);
        assert_eq!(fd.descent, -216.0);
        assert_eq!(fd.stem_v, 82.0);
        assert_eq!(fd.cap_height, Some(662.0));
        let ff2 = fd.font_file2_ref.as_ref().expect("should have FontFile2");
        assert_eq!(ff2.obj_num, 100);
    }

    #[test]
    fn test_font_descriptor_all_font_file_refs() {
        let mut desc = PdfDict::new();
        desc.insert(b"FontName".to_vec(), PdfObject::Name(b"Test".to_vec()));
        desc.insert(
            b"FontFile".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 10,
                gen_num: 0,
            }),
        );
        desc.insert(
            b"FontFile2".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 20,
                gen_num: 0,
            }),
        );
        desc.insert(
            b"FontFile3".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 30,
                gen_num: 0,
            }),
        );

        let fd = parse_font_descriptor(&desc).expect("should parse");
        assert_eq!(fd.font_file_ref.as_ref().unwrap().obj_num, 10);
        assert_eq!(fd.font_file2_ref.as_ref().unwrap().obj_num, 20);
        assert_eq!(fd.font_file3_ref.as_ref().unwrap().obj_num, 30);
    }
}

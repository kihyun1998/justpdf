use super::agl::AGL;
use super::builtin_encoding_tables::{SYMBOL_FROM_UNICODE, ZAPF_DINGBATS_FROM_UNICODE};
use super::encoding_tables::{
    MAC_ROMAN_TO_UNICODE, STANDARD_TO_UNICODE, SYMBOL_GLYPH_NAMES, ZAPF_DINGBATS_GLYPH_NAMES,
};
use crate::object::PdfObject;

/// PDF text encoding type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    StandardEncoding,
    MacRomanEncoding,
    WinAnsiEncoding,
    PDFDocEncoding,
    /// Identity (pass-through, for CID fonts).
    Identity,
    /// The Symbol font's built-in encoding, which no `/Encoding` names.
    Symbol,
    /// The ZapfDingbats font's built-in encoding, which no `/Encoding` names.
    ZapfDingbats,
}

impl Encoding {
    pub fn from_name(name: &[u8]) -> Self {
        match name {
            b"StandardEncoding" => Self::StandardEncoding,
            b"MacRomanEncoding" => Self::MacRomanEncoding,
            b"WinAnsiEncoding" => Self::WinAnsiEncoding,
            b"PDFDocEncoding" => Self::PDFDocEncoding,
            b"Identity-H" | b"Identity-V" => Self::Identity,
            _ => Self::StandardEncoding,
        }
    }
}

/// Decode a PDF byte string to a Unicode string using the given encoding.
pub fn decode_text(bytes: &[u8], encoding: Encoding) -> String {
    // Check for UTF-16BE BOM
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        return decode_utf16be(&bytes[2..]);
    }

    // Check for UTF-8 BOM
    if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }

    match encoding {
        Encoding::WinAnsiEncoding => decode_winansi(bytes),
        Encoding::MacRomanEncoding => decode_table(bytes, &MAC_ROMAN_TO_UNICODE),
        Encoding::PDFDocEncoding => decode_pdfdoc(bytes),
        Encoding::StandardEncoding => decode_table(bytes, &STANDARD_TO_UNICODE),
        Encoding::Identity => {
            // Try UTF-8 first
            String::from_utf8_lossy(bytes).into_owned()
        }
        Encoding::Symbol => decode_glyph_names(bytes, &SYMBOL_GLYPH_NAMES, encoding),
        Encoding::ZapfDingbats => decode_glyph_names(bytes, &ZAPF_DINGBATS_GLYPH_NAMES, encoding),
    }
}

fn decode_glyph_names(bytes: &[u8], names: &[&str; 256], encoding: Encoding) -> String {
    bytes
        .iter()
        .filter_map(|&b| glyph_name_text(names[usize::from(b)].as_bytes(), encoding))
        .collect()
}

/// The text of the glyph `name` in a font with the base encoding `encoding`:
/// a ZapfDingbats glyph's own character, else [`glyph_name_to_unicode`]'s.
pub(crate) fn glyph_name_text(name: &[u8], encoding: Encoding) -> Option<String> {
    let dingbat = match encoding {
        Encoding::ZapfDingbats => dingbat(name),
        _ => None,
    };
    dingbat
        .map(String::from)
        .or_else(|| glyph_name_to_unicode(name))
}

/// The character of the ZapfDingbats glyph `name`, whose names the Adobe Glyph
/// List does not have.
fn dingbat(name: &[u8]) -> Option<char> {
    let code = (0..=255u8)
        .zip(&ZAPF_DINGBATS_GLYPH_NAMES)
        .find(|(_, n)| !n.is_empty() && n.as_bytes() == name)?
        .0;
    ZAPF_DINGBATS_FROM_UNICODE
        .iter()
        .find(|(_, c)| *c == code)
        .map(|(u, _)| *u)
}

/// The characters the built-in encoding of Symbol or ZapfDingbats has a code
/// for, sorted, several to some codes. Empty for another encoding.
pub(crate) fn built_in_characters(encoding: Encoding) -> &'static [(char, u8)] {
    match encoding {
        Encoding::Symbol => SYMBOL_FROM_UNICODE,
        Encoding::ZapfDingbats => ZAPF_DINGBATS_FROM_UNICODE,
        _ => &[],
    }
}

fn decode_utf16be(bytes: &[u8]) -> String {
    let mut chars = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        let code = ((bytes[i] as u16) << 8) | bytes[i + 1] as u16;
        i += 2;

        // Handle surrogate pairs
        if (0xD800..=0xDBFF).contains(&code) && i + 1 < bytes.len() {
            let low = ((bytes[i] as u16) << 8) | bytes[i + 1] as u16;
            if (0xDC00..=0xDFFF).contains(&low) {
                i += 2;
                let cp = 0x10000 + ((code as u32 - 0xD800) << 10) + (low as u32 - 0xDC00);
                if let Some(c) = char::from_u32(cp) {
                    chars.push(c);
                }
                continue;
            }
        }

        if let Some(c) = char::from_u32(code as u32) {
            chars.push(c);
        }
    }
    chars.into_iter().collect()
}

/// The character a WinAnsi code draws, or `None` for a code with no glyph
/// (0x81, 0x8D, 0x8F, 0x90, 0x9D).
pub(crate) fn winansi_char(code: u8) -> Option<char> {
    match code {
        0x81 | 0x8D | 0x8F | 0x90 | 0x9D => None,
        _ => Some(WINANSI_TO_UNICODE[code as usize]),
    }
}

/// `text` as WinAnsi (Windows-1252) codes, one byte per character: ASCII as
/// it is, any other character its WinAnsi code, or `?` when it has none.
pub fn encode_winansi(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| winansi_code(c).unwrap_or(b'?'))
        .collect()
}

/// The WinAnsi (Windows-1252) code of `c`: ASCII as it is, `None` when `c`
/// has no code.
pub(crate) fn winansi_code(c: char) -> Option<u8> {
    if c.is_ascii() {
        return Some(c as u8);
    }
    (0x80..=0xFF).find(|&code| winansi_char(code) == Some(c))
}

/// The Symbol built-in encoding's code of `c`, `None` when it has none.
pub(crate) fn symbol_code(c: char) -> Option<u8> {
    table_code(SYMBOL_FROM_UNICODE, c)
}

/// The ZapfDingbats built-in encoding's code of `c`, `None` when it has none.
pub(crate) fn zapf_dingbats_code(c: char) -> Option<u8> {
    table_code(ZAPF_DINGBATS_FROM_UNICODE, c)
}

/// `c`'s code in a Unicode-to-code table sorted by Unicode.
fn table_code(table: &[(char, u8)], c: char) -> Option<u8> {
    table
        .binary_search_by_key(&c, |&(u, _)| u)
        .ok()
        .map(|i| table[i].1)
}

/// WinAnsi (Windows-1252) decoding.
fn decode_winansi(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| WINANSI_TO_UNICODE[b as usize])
        .collect()
}

/// Decoding through a code-to-Unicode table; a code mapped to '\0' has no glyph and yields nothing.
fn decode_table(bytes: &[u8], table: &[char; 256]) -> String {
    bytes
        .iter()
        .map(|&b| table[b as usize])
        .filter(|&c| c != '\0')
        .collect()
}

/// The code-to-glyph-name pairs of an encoding dictionary's `/Differences` array
/// (`[code name name ... code name ...]`: each name takes the next code).
pub fn parse_differences(differences: &[PdfObject]) -> Vec<(u8, Vec<u8>)> {
    let mut result = Vec::new();
    let mut current_code: Option<u8> = None;
    for obj in differences {
        if let Some(n) = obj.as_i64() {
            current_code = u8::try_from(n).ok();
        } else if let (PdfObject::Name(name), Some(code)) = (obj, current_code) {
            result.push((code, name.clone()));
            current_code = code.checked_add(1);
        }
    }
    result
}

/// The Unicode text of a glyph name, by the Adobe Glyph List rules: the part
/// before the first `.`, split at `_`, each component looked up in the AGL or
/// read as `uniXXXX...` / `uXXXX`-`uXXXXXX`. `None` when nothing maps.
pub fn glyph_name_to_unicode(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    let base = name.split('.').next().unwrap_or("");
    let text: String = base
        .split('_')
        .filter_map(glyph_component_to_unicode)
        .collect();
    (!text.is_empty()).then_some(text)
}

fn glyph_component_to_unicode(component: &str) -> Option<String> {
    if let Ok(i) = AGL.binary_search_by(|(name, _)| name.as_bytes().cmp(component.as_bytes())) {
        return Some(AGL[i].1.to_string());
    }
    let upper_hex = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
    };
    if let Some(hex) = component.strip_prefix("uni")
        && hex.len() % 4 == 0
        && upper_hex(hex)
    {
        let chars: Option<String> = (0..hex.len())
            .step_by(4)
            .map(|i| {
                u32::from_str_radix(&hex[i..i + 4], 16)
                    .ok()
                    .and_then(char::from_u32)
            })
            .collect();
        if chars.is_some() {
            return chars;
        }
    }
    if let Some(hex) = component.strip_prefix('u')
        && (4..=6).contains(&hex.len())
        && upper_hex(hex)
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(String::from);
    }
    None
}

/// PDFDocEncoding decoding.
fn decode_pdfdoc(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| PDFDOC_TO_UNICODE[b as usize])
        .collect()
}

/// Windows-1252 to Unicode mapping table.
static WINANSI_TO_UNICODE: [char; 256] = {
    let mut table = ['\0'; 256];
    let mut i = 0;
    while i < 128 {
        table[i] = i as u8 as char;
        i += 1;
    }
    while i < 256 {
        table[i] = i as u8 as char; // default: Latin-1
        i += 1;
    }
    // Windows-1252 specific mappings (0x80-0x9F)
    table[0x80] = '\u{20AC}'; // Euro sign
    table[0x82] = '\u{201A}'; // Single low-9 quotation mark
    table[0x83] = '\u{0192}'; // Latin small letter f with hook
    table[0x84] = '\u{201E}'; // Double low-9 quotation mark
    table[0x85] = '\u{2026}'; // Horizontal ellipsis
    table[0x86] = '\u{2020}'; // Dagger
    table[0x87] = '\u{2021}'; // Double dagger
    table[0x88] = '\u{02C6}'; // Modifier letter circumflex accent
    table[0x89] = '\u{2030}'; // Per mille sign
    table[0x8A] = '\u{0160}'; // Latin capital letter S with caron
    table[0x8B] = '\u{2039}'; // Single left-pointing angle quotation mark
    table[0x8C] = '\u{0152}'; // Latin capital ligature OE
    table[0x8E] = '\u{017D}'; // Latin capital letter Z with caron
    table[0x91] = '\u{2018}'; // Left single quotation mark
    table[0x92] = '\u{2019}'; // Right single quotation mark
    table[0x93] = '\u{201C}'; // Left double quotation mark
    table[0x94] = '\u{201D}'; // Right double quotation mark
    table[0x95] = '\u{2022}'; // Bullet
    table[0x96] = '\u{2013}'; // En dash
    table[0x97] = '\u{2014}'; // Em dash
    table[0x98] = '\u{02DC}'; // Small tilde
    table[0x99] = '\u{2122}'; // Trade mark sign
    table[0x9A] = '\u{0161}'; // Latin small letter s with caron
    table[0x9B] = '\u{203A}'; // Single right-pointing angle quotation mark
    table[0x9C] = '\u{0153}'; // Latin small ligature oe
    table[0x9E] = '\u{017E}'; // Latin small letter z with caron
    table[0x9F] = '\u{0178}'; // Latin capital letter Y with diaeresis
    table
};

/// PDFDocEncoding to Unicode (identical to WinAnsi for most codes).
static PDFDOC_TO_UNICODE: [char; 256] = {
    let mut table = WINANSI_TO_UNICODE;
    // PDFDocEncoding differences from WinAnsi in 0x80-0x9F and some control chars
    // (Simplified: use WinAnsi as base)
    table[0x7F] = '\u{FFFD}'; // Undefined
    table[0x80] = '\u{2022}'; // Bullet (different from WinAnsi)
    table[0xAD] = '\u{00AD}'; // Soft hyphen
    table
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_winansi_keeps_ascii() {
        let ascii: String = (0u8..0x80).map(char::from).collect();
        assert_eq!(encode_winansi(&ascii), (0u8..0x80).collect::<Vec<_>>());
    }

    #[test]
    fn encode_winansi_maps_latin_and_cp1252_characters() {
        assert_eq!(encode_winansi("café"), [0x63, 0x61, 0x66, 0xE9]);
        assert_eq!(encode_winansi("€"), [0x80]);
        assert_eq!(encode_winansi("—"), [0x97]);
        assert_eq!(encode_winansi("\u{201C}"), [0x93]);
        assert_eq!(encode_winansi("\u{A0}ÿ"), [0xA0, 0xFF]);
    }

    #[test]
    fn encode_winansi_substitutes_question_mark() {
        assert_eq!(encode_winansi("한"), [b'?']);
        // U+0081 has no glyph in WinAnsi although the decode table maps 0x81 to it.
        assert_eq!(encode_winansi("\u{81}"), [b'?']);
        assert_eq!(
            encode_winansi("a é € — \u{201C} 한글 😀"),
            [
                b'a', b' ', 0xE9, b' ', 0x80, b' ', 0x97, b' ', 0x93, b' ', b'?', b'?', b' ', b'?'
            ]
        );
    }

    #[test]
    fn encode_winansi_round_trips_through_decode() {
        let text = "café — €“ok” ÿ";
        assert_eq!(
            decode_text(&encode_winansi(text), Encoding::WinAnsiEncoding),
            text
        );
    }

    #[test]
    fn agl_is_sorted_for_binary_search() {
        assert!(
            AGL.windows(2)
                .all(|w| w[0].0.as_bytes() < w[1].0.as_bytes())
        );
    }

    #[test]
    fn glyph_names_follow_the_agl_rules() {
        assert_eq!(glyph_name_to_unicode(b"eacute").as_deref(), Some("\u{e9}"));
        assert_eq!(glyph_name_to_unicode(b"a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_name_to_unicode(b"f_f_i").as_deref(), Some("ffi"));
        assert_eq!(glyph_name_to_unicode(b"uni00410042").as_deref(), Some("AB"));
        assert_eq!(
            glyph_name_to_unicode(b"u1F600").as_deref(),
            Some("\u{1F600}")
        );
        // lower-case hex is not a uni name
        assert_eq!(glyph_name_to_unicode(b"uni00e9"), None);
        assert_eq!(glyph_name_to_unicode(b"g123"), None);
        // a surrogate is not a character
        assert_eq!(glyph_name_to_unicode(b"uniD800"), None);
    }

    #[test]
    fn every_built_in_code_with_a_glyph_decodes_to_a_character_with_that_code() {
        for (encoding, names) in [
            (Encoding::Symbol, &SYMBOL_GLYPH_NAMES),
            (Encoding::ZapfDingbats, &ZAPF_DINGBATS_GLYPH_NAMES),
        ] {
            for (code, name) in (0..=255u8).zip(names) {
                let text = decode_text(&[code], encoding);
                let codes: Vec<u8> = text
                    .chars()
                    .filter_map(|c| table_code(built_in_characters(encoding), c))
                    .collect();
                let expected = if name.is_empty() { vec![] } else { vec![code] };
                assert_eq!(codes, expected, "{encoding:?} {code:#04X} {name} {text:?}");
            }
        }
    }

    #[test]
    fn a_differences_code_is_read_from_an_integer_or_a_real() {
        for code in [PdfObject::Integer(65), PdfObject::Real(65.0)] {
            let differences = [
                code.clone(),
                PdfObject::Name(b"one".to_vec()),
                PdfObject::Name(b"two".to_vec()),
            ];
            assert_eq!(
                parse_differences(&differences),
                [(65, b"one".to_vec()), (66, b"two".to_vec())],
                "{code:?}"
            );
        }
    }

    #[test]
    fn test_decode_ascii() {
        let result = decode_text(b"Hello", Encoding::WinAnsiEncoding);
        assert_eq!(result, "Hello");
    }

    #[test]
    fn test_decode_utf16be_bom() {
        let data = [0xFE, 0xFF, 0x00, 0x48, 0x00, 0x69]; // "Hi"
        let result = decode_text(&data, Encoding::WinAnsiEncoding);
        assert_eq!(result, "Hi");
    }

    #[test]
    fn test_decode_winansi_special() {
        // Euro sign (0x80 in WinAnsi)
        let result = decode_text(&[0x80], Encoding::WinAnsiEncoding);
        assert_eq!(result, "\u{20AC}");
    }

    #[test]
    fn test_encoding_from_name() {
        assert_eq!(
            Encoding::from_name(b"WinAnsiEncoding"),
            Encoding::WinAnsiEncoding
        );
        assert_eq!(
            Encoding::from_name(b"MacRomanEncoding"),
            Encoding::MacRomanEncoding
        );
        assert_eq!(Encoding::from_name(b"Identity-H"), Encoding::Identity);
    }
}

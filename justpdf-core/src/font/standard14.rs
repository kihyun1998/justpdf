use std::sync::LazyLock;

use super::recovery::standard14_variant;
use super::standard14_tables::STANDARD14_GLYPH_WIDTHS;
use super::{Encoding, encoding_glyph_name};

/// Check if a font name is one of the PDF Standard 14 fonts.
pub fn is_standard14(name: &[u8]) -> bool {
    // Strip subset prefix (e.g., "ABCDEF+Helvetica" → "Helvetica")
    let name = strip_subset_prefix(name);

    matches!(
        name,
        b"Courier"
            | b"Courier-Bold"
            | b"Courier-Oblique"
            | b"Courier-BoldOblique"
            | b"Helvetica"
            | b"Helvetica-Bold"
            | b"Helvetica-Oblique"
            | b"Helvetica-BoldOblique"
            | b"Times-Roman"
            | b"Times-Bold"
            | b"Times-Italic"
            | b"Times-BoldItalic"
            | b"Symbol"
            | b"ZapfDingbats"
    )
}

/// The AFM `Ascender` and the magnitude of `Descender` of a Standard 14 font,
/// in 1/1000 units. `None` for Symbol, ZapfDingbats and other fonts, whose
/// AFM gives neither.
pub fn standard14_ascent_descent(name: &[u8]) -> Option<(f64, f64)> {
    let name = strip_subset_prefix(name);
    if name.starts_with(b"Courier") {
        Some((629.0, 157.0))
    } else if name.starts_with(b"Helvetica") {
        Some((718.0, 207.0))
    } else if name.starts_with(b"Times") {
        Some((683.0, 217.0))
    } else {
        None
    }
}

/// A Standard 14 font: its name, and its glyph widths by glyph name in 1/1000
/// units, sorted by name: the AFM's, and the bundled substitute's advances for
/// the names the AFM lacks. The Courier fonts list none: every glyph of theirs
/// has the font's default width.
pub(super) type Standard14Font = (&'static str, &'static [(&'static str, u16)]);

/// The Standard 14 font `name` names, a subset tag aside.
pub(super) fn standard14_font(name: &[u8]) -> Option<&'static Standard14Font> {
    let name = strip_subset_prefix(name);
    STANDARD14_GLYPH_WIDTHS
        .iter()
        .find(|(font, _)| font.as_bytes() == name)
}

/// The AFM widths of a Standard 14 font for char codes 0-255, in 1/1000
/// units: by WinAnsiEncoding for the Courier, Helvetica and Times families,
/// by the built-in encoding for Symbol and ZapfDingbats. A code with no glyph
/// has the width 600 in Courier, 278 in Helvetica, 250 in Times and 500 in the
/// other two; every code is 500 in a font of another name.
pub fn standard14_widths(name: &[u8]) -> Vec<f64> {
    standard14_width_table(name).to_vec()
}

/// [`standard14_widths`], shared.
pub(super) fn standard14_width_table(name: &[u8]) -> &'static [f64] {
    static BY_CODE: LazyLock<Vec<(&str, Vec<f64>)>> = LazyLock::new(|| {
        STANDARD14_GLYPH_WIDTHS
            .iter()
            .map(|font| {
                let base = match font.0 {
                    "Symbol" | "ZapfDingbats" => None,
                    _ => Some(Encoding::WinAnsiEncoding),
                };
                (font.0, encoded_standard14_widths(font, base, &[]))
            })
            .collect()
    });

    let table = |name: &[u8]| {
        BY_CODE
            .iter()
            .find(|(font, _)| font.as_bytes() == name)
            .map(|(_, widths)| widths.as_slice())
    };
    let name = strip_subset_prefix(name);
    table(name)
        .or_else(|| table(standard14_variant(name)?))
        .unwrap_or(&[500.0; 256])
}

/// The built-in encoding of the Standard 14 font `name` where it is the font's
/// own, as in Symbol and ZapfDingbats; the other twelve have StandardEncoding.
pub(super) fn own_encoding(name: &[u8]) -> Option<Encoding> {
    match name {
        b"Symbol" => Some(Encoding::Symbol),
        b"ZapfDingbats" => Some(Encoding::ZapfDingbats),
        _ => None,
    }
}

/// The widths of `font` for char codes 0-255 under the base encoding
/// `explicit_base`, if its dictionary names one, and `differences`: each
/// code's is that of the glyph [`cff_simple_glyph`] draws for it in a program
/// of that font.
///
/// [`cff_simple_glyph`]: super::cff_simple_glyph
pub(super) fn encoded_standard14_widths(
    font: &Standard14Font,
    explicit_base: Option<Encoding>,
    differences: &[(u8, Vec<u8>)],
) -> Vec<f64> {
    let (name, glyph_widths) = *font;
    let built_in = own_encoding(name.as_bytes()).unwrap_or(Encoding::StandardEncoding);
    let default_width = match name {
        "Symbol" | "ZapfDingbats" => 500,
        _ if name.starts_with("Courier") => 600,
        _ if name.starts_with("Helvetica") => 278,
        _ => 250,
    };
    (0..=255u8)
        .map(|code| {
            let glyph = encoding_glyph_name(code, explicit_base, differences)
                .or_else(|| encoding_glyph_name(code, Some(built_in), &[]));
            let width = glyph
                .and_then(|glyph| {
                    glyph_widths
                        .binary_search_by_key(&glyph, |&(name, _)| name)
                        .ok()
                })
                .map_or(default_width, |i| glyph_widths[i].1);
            f64::from(width)
        })
        .collect()
}

/// `name` without its subset tag: six upper-case letters and `+`.
pub(super) fn strip_subset_prefix(name: &[u8]) -> &[u8] {
    if name.len() > 7 && name[6] == b'+' && name[..6].iter().all(|&b| b.is_ascii_uppercase()) {
        &name[7..]
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_standard14() {
        assert!(is_standard14(b"Helvetica"));
        assert!(is_standard14(b"Courier-Bold"));
        assert!(is_standard14(b"Times-Roman"));
        assert!(is_standard14(b"Symbol"));
        assert!(is_standard14(b"ZapfDingbats"));
        assert!(!is_standard14(b"Arial"));
        assert!(!is_standard14(b"CustomFont"));
    }

    #[test]
    fn test_subset_prefix() {
        assert!(is_standard14(b"ABCDEF+Helvetica"));
        assert!(is_standard14(b"XYZABC+Times-Roman"));
        assert!(!is_standard14(b"ABCDEF+CustomFont"));
    }

    #[test]
    fn test_courier_monospaced() {
        let widths = standard14_widths(b"Courier");
        // All widths should be 600 for Courier
        assert!(widths.iter().all(|&w| (w - 600.0).abs() < 0.1));
    }

    #[test]
    fn test_helvetica_widths() {
        let widths = standard14_widths(b"Helvetica");
        assert_eq!(widths[32], 278.0); // space
        assert_eq!(widths[65], 667.0); // A
        assert_eq!(widths[97], 556.0); // a
    }

    #[test]
    fn text_font_widths_are_by_win_ansi_code() {
        let widths = standard14_widths(b"Helvetica-Bold");
        assert_eq!(widths[0x69], 278.0); // i
        assert_eq!(widths[0x80], 556.0); // Euro
        assert_eq!(widths[0x97], 1000.0); // emdash
        assert_eq!(standard14_widths(b"Times-Italic")[0xE9], 444.0); // eacute
    }

    #[test]
    fn symbol_and_zapf_dingbats_widths_are_by_built_in_code() {
        assert_eq!(standard14_widths(b"Symbol")[0x61], 631.0); // alpha
        assert_eq!(standard14_widths(b"ZapfDingbats")[0x21], 974.0); // a1
    }

    #[test]
    fn a_name_that_starts_with_a_family_takes_the_variant_its_style_words_pick() {
        for (name, variant) in [
            (&b"Helvetica-Narrow-Bold"[..], &b"Helvetica-Bold"[..]),
            (b"Times-BoldOblique", b"Times-BoldItalic"),
            (b"ABCDEF+Times", b"Times-Roman"),
        ] {
            assert_eq!(standard14_widths(name), standard14_widths(variant));
        }
        assert_ne!(
            standard14_widths(b"Helvetica-Bold"),
            standard14_widths(b"Helvetica")
        );
    }

    #[test]
    fn a_name_of_no_family_is_500_throughout() {
        assert_eq!(standard14_widths(b"Arial"), vec![500.0; 256]);
    }
}

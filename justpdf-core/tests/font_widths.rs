//! Text extraction places a simple font's glyphs by its `/Widths`, direct or
//! indirect, and a Standard 14 font's without `/Widths` by its AFM widths.

use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::extract_page_text;

/// A one-page PDF showing the string operand `shown` at 10 pt from x = 10 in
/// `base_font` as `/F1`, whose dictionary ends with `entries`; `extra` are
/// objects numbered from 6.
fn pdf(base_font: &str, entries: &str, shown: &str, extra: &[&str]) -> PdfDocument {
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} {entries} >>");
    let content = format!("BT /F1 10 Tf 10 100 Td {shown} Tj ET");
    let stream = format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
        font,
        stream,
    ];
    objects.extend(extra.iter().map(|s| s.to_string()));

    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    PdfDocument::from_bytes(out).unwrap()
}

/// The x of each character extracted from `(ABC)` in Helvetica, rounded to
/// 0.01 pt.
fn char_xs(entries: &str, extra: &[&str]) -> Vec<f64> {
    xs(&pdf("Helvetica", entries, "(ABC)", extra))
}

/// The x of each extracted character, rounded to 0.01 pt.
fn xs(doc: &PdfDocument) -> Vec<f64> {
    let page = get_page(doc, 0).unwrap();
    extract_page_text(doc, &page)
        .unwrap()
        .chars
        .iter()
        .map(|c| (c.x * 100.0).round() / 100.0)
        .collect()
}

#[test]
fn indirect_widths_place_the_glyphs() {
    // A, B, C are 100, 2000 and 300 units: at 10 pt, B starts 1 pt after A
    // and C 20 pt after B.
    let xs = char_xs(
        "/FirstChar 65 /LastChar 67 /Widths 6 0 R",
        &["[100 2000 300]"],
    );
    assert_eq!(xs, vec![10.0, 11.0, 31.0]);
}

#[test]
fn an_indirect_first_char_is_read() {
    let xs = char_xs(
        "/FirstChar 6 0 R /LastChar 67 /Widths [100 2000 300]",
        &["65"],
    );
    assert_eq!(xs, vec![10.0, 11.0, 31.0]);
}

#[test]
fn indirect_width_elements_are_read() {
    let xs = char_xs(
        "/FirstChar 65 /LastChar 67 /Widths [100 6 0 R 300]",
        &["2000"],
    );
    assert_eq!(xs, vec![10.0, 11.0, 31.0]);
}

#[test]
fn only_a_type3_font_has_a_font_matrix() {
    let xs = char_xs(
        "/FirstChar 65 /LastChar 67 /Widths [100 2000 300] /FontMatrix [0.01 0 0 0.01 0 0]",
        &[],
    );
    assert_eq!(xs, vec![10.0, 11.0, 31.0]);
}

#[test]
fn a_widths_reference_that_does_not_resolve_is_ignored() {
    // Object 9 does not exist: Helvetica's built-in widths apply, as with no /Widths.
    let unresolved = char_xs("/FirstChar 65 /LastChar 67 /Widths 9 0 R", &[]);
    assert_eq!(unresolved, char_xs("", &[]));
}

/// The advance, in 1/1000 units, of the first glyph of `shown`, a string of
/// two, in `base_font` with no `/Widths`.
fn advance(base_font: &str, entries: &str, shown: &str) -> f64 {
    let xs = xs(&pdf(base_font, entries, shown, &[]));
    assert_eq!(xs.len(), 2, "{base_font} {entries} {shown}");
    ((xs[1] - xs[0]) * 100.0).round()
}

#[test]
fn a_standard_14_font_without_widths_advances_by_its_own_variant() {
    for (base_font, shown, width) in [
        ("Helvetica", "(ii)", 222.0),
        ("Helvetica-Bold", "(ii)", 278.0),
        ("Helvetica-Oblique", "(ii)", 222.0),
        ("Helvetica-BoldOblique", "(ii)", 278.0),
        ("Times-Roman", "(mm)", 778.0),
        ("Times-Bold", "(mm)", 833.0),
        ("Times-Italic", "(mm)", 722.0),
        ("Times-BoldItalic", "(mm)", 778.0),
        ("Courier-Bold", "(ii)", 600.0),
        ("ABCDEF+Helvetica-Bold", "(ii)", 278.0),
    ] {
        assert_eq!(advance(base_font, "", shown), width, "{base_font}");
    }
}

#[test]
fn a_standard_14_font_without_widths_advances_by_the_glyph_its_encoding_names() {
    for (entries, shown, width) in [
        // eacute
        ("/Encoding /WinAnsiEncoding", "<E9E9>", 556.0),
        // Eacute in MacRomanEncoding, not in StandardEncoding
        ("/Encoding /MacRomanEncoding", "<8383>", 667.0),
        // With no /Encoding, StandardEncoding: AE, quoteright.
        ("", "<E1E1>", 1000.0),
        ("", "<2727>", 222.0),
        // quotesingle
        ("/Encoding /WinAnsiEncoding", "<2727>", 191.0),
        ("/Encoding << /Differences [65 /i] >>", "(AA)", 222.0),
        // A code /Differences does not name keeps the base encoding's name.
        (
            "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /i] >>",
            "<E9E9>",
            556.0,
        ),
    ] {
        assert_eq!(advance("Helvetica", entries, shown), width, "{entries}");
    }
}

#[test]
fn symbol_and_zapf_dingbats_without_widths_advance_by_their_built_in_encodings() {
    for (base_font, entries, shown, width) in [
        // alpha, a1
        ("Symbol", "", "(aa)", 631.0),
        ("ZapfDingbats", "", "(!!)", 974.0),
        // An encoding dictionary without /BaseEncoding keeps the built-in one.
        (
            "Symbol",
            "/Encoding << /Differences [65 /beta] >>",
            "(aa)",
            631.0,
        ),
        (
            "Symbol",
            "/Encoding << /Differences [65 /beta] >>",
            "(AA)",
            549.0,
        ),
    ] {
        assert_eq!(
            advance(base_font, entries, shown),
            width,
            "{base_font} {entries}"
        );
    }
}

#[test]
fn a_glyph_without_an_afm_width_keeps_the_fonts_default() {
    for (base_font, width) in [
        ("Helvetica-Bold", 278.0),
        ("Times-Italic", 250.0),
        ("Courier", 600.0),
        ("Symbol", 500.0),
    ] {
        let entries = "/Encoding << /Differences [65 /uni0416] >>";
        assert_eq!(advance(base_font, entries, "(AA)"), width, "{base_font}");
    }
}

#[test]
fn a_standard_14_font_with_widths_keeps_them() {
    let entries = "/FirstChar 105 /LastChar 105 /Widths [900]";
    assert_eq!(advance("Helvetica-Bold", entries, "(ii)"), 900.0);
}

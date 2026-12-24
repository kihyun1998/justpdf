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
    pdf_with_font(&font, shown, extra)
}

/// [`pdf`] with the whole font dictionary `font`.
fn pdf_with_font(font: &str, shown: &str, extra: &[&str]) -> PdfDocument {
    let content = format!("BT /F1 10 Tf 10 100 Td {shown} Tj ET");
    let stream = format!(
        "<< /Length {} >>\nstream\n{content}\nendstream",
        content.len()
    );
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
        font.to_string(),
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
fn a_font_drawn_with_a_substitute_and_without_widths_advances_by_the_substitutes_afm_widths() {
    let win_ansi = "/Encoding /WinAnsiEncoding";
    for (base_font, entries, shown, width) in [
        ("Arial", "", "(ii)", 222.0),
        ("ABCDEF+Arial-BoldMT", "", "(ii)", 278.0),
        ("TimesNewRomanPSMT", "", "(mm)", 778.0),
        ("Consolas", "", "(ii)", 600.0),
        ("Unheard", "", "(AA)", 667.0),
        // eacute; with no /Encoding, 0xE1 is AE.
        ("Arial", win_ansi, "<E9E9>", 556.0),
        ("Arial", "", "<E1E1>", 1000.0),
        // /MissingWidth is for the codes outside /Widths.
        ("Arial", &missing_width("300"), "(ii)", 222.0),
    ] {
        assert_eq!(advance(base_font, entries, shown), width, "{base_font}");
    }
}

#[test]
fn a_font_no_substitute_draws_does_not_take_afm_widths() {
    let embedded = |descriptor: &str| {
        format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /Arial \
             /FontDescriptor << /Type /FontDescriptor {descriptor} >> >>"
        )
    };
    for font in [
        embedded("/FontName /Arial /FontFile2 6 0 R"),
        embedded("/FontName /Arial /FontFile3 6 0 R"),
        embedded("/FontFile 6 0 R"),
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /CharProcs << >> \
         /Encoding << /Differences [105 /i] >> >>"
            .to_string(),
        "<< /Type /Font /Subtype /Type0 /BaseFont /Arial /Encoding /WinAnsiEncoding >>".to_string(),
    ] {
        let doc = pdf_with_font(&font, "(ii)", &["<< /Length 0 >>\nstream\n\nendstream"]);
        let xs = xs(&doc);
        assert_eq!(xs.last(), Some(&(xs.len() as f64 * 10.0)), "{font}");
    }
    let no_program = embedded("/FontName /Arial /FontFile2 null");
    let doc = pdf_with_font(&no_program, "(ii)", &[]);
    assert_eq!(xs(&doc), vec![10.0, 12.22]);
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
        // Nor does a named encoding replace it.
        ("Symbol", "/Encoding /WinAnsiEncoding", "(aa)", 631.0),
        ("SymbolMT", "/Encoding /MacRomanEncoding", "(aa)", 631.0),
        ("ZapfDingbats", "/Encoding /WinAnsiEncoding", "(!!)", 974.0),
        ("Wingdings-Regular", "", "(!!)", 974.0),
        (
            "Wingdings-Regular",
            "/Encoding /WinAnsiEncoding",
            "(!!)",
            974.0,
        ),
        (
            "Symbol",
            "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /beta] >>",
            "(Aa)",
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

/// The advance, in 1/1000 units, of the first `A` of `(AB)` in a font whose
/// `/Widths` give only `B`.
fn advance_outside_widths(base_font: &str, entries: &str) -> f64 {
    let widths = format!("/FirstChar 66 /LastChar 66 /Widths [500] {entries}");
    advance(base_font, &widths, "(AB)")
}

fn missing_width(width: &str) -> String {
    format!(
        "/FontDescriptor << /Type /FontDescriptor /FontName /F /Flags 32 /MissingWidth {width} >>"
    )
}

#[test]
fn a_code_outside_widths_advances_by_missing_width() {
    for base_font in ["Test", "Helvetica", "Courier"] {
        assert_eq!(
            advance_outside_widths(base_font, &missing_width("300")),
            300.0,
            "{base_font}"
        );
    }
}

#[test]
fn an_indirect_missing_width_is_read() {
    let entries = format!(
        "/FirstChar 66 /LastChar 66 /Widths [500] {}",
        missing_width("6 0 R")
    );
    let xs = xs(&pdf("Test", &entries, "(AB)", &["300"]));
    assert_eq!(xs, vec![10.0, 13.0]);
}

#[test]
fn missing_width_is_read_from_a_descriptor_without_a_font_name() {
    let descriptor = "/FontDescriptor << /Type /FontDescriptor /MissingWidth 300 >>";
    assert_eq!(advance_outside_widths("Test", descriptor), 300.0);
}

#[test]
fn a_code_outside_widths_without_missing_width_does_not_advance() {
    for (base_font, width) in [
        ("Test", 0.0),
        ("Helvetica", 0.0),
        ("ABCDEF+Symbol", 0.0),
        ("Courier", 600.0),
        ("ABCDEF+Courier-Bold", 600.0),
        ("CourierNewPSMT", 600.0),
    ] {
        assert_eq!(advance_outside_widths(base_font, ""), width, "{base_font}");
    }
}

#[test]
fn widths_end_at_last_char_or_at_the_end_of_the_array() {
    for (entries, width) in [
        // The array goes on past /LastChar.
        ("/FirstChar 60 /LastChar 64 /Widths [1 2 3 4 5 700]", 300.0),
        // It ends before /LastChar.
        ("/FirstChar 60 /LastChar 70 /Widths [1 2 3 4 5]", 300.0),
        ("/FirstChar 60 /LastChar 65 /Widths [1 2 3 4 5 700]", 700.0),
        // No usable /LastChar.
        ("/FirstChar 60 /Widths [1 2 3 4 5 700]", 700.0),
        ("/FirstChar 60 /LastChar 0 /Widths [1 2 3 4 5 700]", 700.0),
    ] {
        let entries = format!("{entries} {}", missing_width("300"));
        assert_eq!(advance("Test", &entries, "(AA)"), width, "{entries}");
    }
}

#[test]
fn widths_without_first_char_start_at_code_0() {
    let entries = format!("/LastChar 65 /Widths [{} 300]", "0 ".repeat(65));
    assert_eq!(advance("Test", &entries, "(AA)"), 300.0);
}

#[test]
fn a_type3_code_outside_widths_does_not_advance() {
    for descriptor in ["", &missing_width("300")] {
        let font = format!(
            "<< /Type /Font /Subtype /Type3 /BaseFont /Courier /FontBBox [0 0 1000 1000] \
             /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << >> /FirstChar 66 /LastChar 66 \
             /Widths [500] /Encoding << /Differences [65 /A /B] >> {descriptor} >>"
        );
        assert_eq!(xs(&pdf_with_font(&font, "(AB)", &[])), vec![10.0, 10.0]);
    }
}

#[test]
fn a_standard_14_font_with_widths_keeps_them() {
    let entries = "/FirstChar 105 /LastChar 105 /Widths [900]";
    assert_eq!(advance("Helvetica-Bold", entries, "(ii)"), 900.0);
}

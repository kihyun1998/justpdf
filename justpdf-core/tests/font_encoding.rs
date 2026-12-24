//! Text extraction through a simple font's `/Encoding` when there is no ToUnicode.

use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::extract_page_text_string;

/// A one-page PDF: Helvetica as `/F1` with the given `/Encoding` value, the
/// page content `content`, and `extra` objects numbered from 6.
fn pdf(encoding: &str, content: &str, extra: &[&str]) -> PdfDocument {
    pdf_in(
        "Helvetica",
        &format!("/Encoding {encoding}"),
        content,
        extra,
    )
}

/// [`pdf`] with `base_font` as `/F1`, whose dictionary ends with `entries`.
fn pdf_in(base_font: &str, entries: &str, content: &str, extra: &[&str]) -> PdfDocument {
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} {entries} >>");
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

/// The extracted text of `pdf(encoding, "BT /F1 12 Tf 10 100 Td {show} Tj ET")`.
fn extract(encoding: &str, show: &str, extra: &[&str]) -> String {
    extract_in("Helvetica", &format!("/Encoding {encoding}"), show, extra)
}

/// [`extract`] with `base_font` as `/F1`, whose dictionary ends with `entries`.
fn extract_in(base_font: &str, entries: &str, show: &str, extra: &[&str]) -> String {
    let content = format!("BT /F1 12 Tf 10 100 Td {show} Tj ET");
    let doc = pdf_in(base_font, entries, &content, extra);
    let page = get_page(&doc, 0).unwrap();
    let text = extract_page_text_string(&doc, &page).unwrap();
    text.trim().to_string()
}

#[test]
fn a_font_drawn_with_the_symbol_or_zapf_dingbats_substitute_decodes_what_is_drawn() {
    for (base_font, shown, text) in [
        // alpha beta chi universal
        ("Symbol", "<61626322>", "αβχ∀"),
        ("ABCDEF+SymbolMT", "<61626322>", "αβχ∀"),
        ("symbol,Bold", "<61626322>", "αβχ∀"),
        // a1 a19 a20
        ("ZapfDingbats", "<213334>", "✁✓✔"),
        ("Wingdings-Regular", "<213334>", "✁✓✔"),
    ] {
        for encoding in [
            "",
            "/Encoding /WinAnsiEncoding",
            "/Encoding /Identity-H",
            "/Encoding << /BaseEncoding /MacRomanEncoding >>",
        ] {
            let extracted = extract_in(base_font, encoding, shown, &[]);
            assert_eq!(extracted, text, "{base_font} {encoding}");
        }
    }
}

#[test]
fn a_text_font_with_symbol_inside_its_name_decodes_by_the_encoding_it_names() {
    for base_font in ["SegoeUISymbol", "ItcSymbol-Book"] {
        let extracted = extract_in(base_font, "/Encoding /WinAnsiEncoding", "(The secret)", &[]);
        assert_eq!(extracted, "The secret", "{base_font}");
    }
}

#[test]
fn differences_name_glyphs_on_top_of_a_built_in_encoding() {
    let entries = "/Encoding << /BaseEncoding /WinAnsiEncoding /Differences [65 /a1 /a20] >>";
    assert_eq!(extract_in("ZapfDingbats", entries, "(AB3)", &[]), "✁✔✓");
    let entries = "/Encoding << /Differences [65 /beta /eacute] >>";
    assert_eq!(extract_in("Symbol", entries, "(ABa)", &[]), "βéα");
}

#[test]
fn an_embedded_symbol_font_decodes_by_the_encoding_it_names() {
    let entries = "/Encoding /WinAnsiEncoding /FontDescriptor \
                   << /Type /FontDescriptor /FontName /Symbol /Flags 4 /FontFile 6 0 R >>";
    let program = "<< /Length 0 >>\nstream\n\nendstream";
    assert_eq!(extract_in("Symbol", entries, "(abc)", &[program]), "abc");
}

#[test]
fn differences_override_the_base_encoding() {
    assert_eq!(extract("<< /Differences [65 /B] >>", "(A)", &[]), "B");
}

#[test]
fn mac_roman_decodes_through_its_own_table() {
    // 0x8E is eacute in MacRoman, Zcaron in WinAnsi.
    assert_eq!(extract("/MacRomanEncoding", "<8E>", &[]), "é");
}

#[test]
fn differences_on_a_win_ansi_base_override_only_the_listed_codes() {
    let enc = "<< /BaseEncoding /WinAnsiEncoding /Differences [65 /B] >>";
    // A -> B (listed), B -> B, 0x80 -> Euro (WinAnsi), 0x8E -> Zcaron (WinAnsi)
    assert_eq!(extract(enc, "<41 42 80 8E>", &[]), "BB€Ž");
}

#[test]
fn differences_run_assigns_consecutive_codes() {
    let enc = "<< /Differences [65 /x /y 97 /z] >>";
    assert_eq!(extract(enc, "(ABa)", &[]), "xyz");
}

#[test]
fn unknown_glyph_name_yields_no_letter() {
    let out = extract("<< /Differences [65 /g123] >>", "(AC)", &[]);
    assert!(!out.contains('A'), "{out:?}");
    assert!(out.contains('C'), "{out:?}");
}

#[test]
fn uni_and_u_glyph_names_decode() {
    let enc = "<< /Differences [65 /uni00E9 /u1F600 /f_i] >>";
    assert_eq!(extract(enc, "(ABC)", &[]), "é😀fi");
}

#[test]
fn to_unicode_wins_over_differences() {
    let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
                /CMapName /Test def 1 begincodespacerange <00> <FF> endcodespacerange \
                1 beginbfchar <41> <005A> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end";
    let tounicode = format!("<< /Length {} >>\nstream\n{cmap}\nendstream", cmap.len());
    let doc = {
        let font_with_tu = "<< /Differences [65 /B] >> /ToUnicode 6 0 R";
        pdf(
            font_with_tu,
            "BT /F1 12 Tf 10 100 Td (A) Tj ET",
            &[&tounicode],
        )
    };
    let page = get_page(&doc, 0).unwrap();
    assert_eq!(extract_page_text_string(&doc, &page).unwrap().trim(), "Z");
}

#[test]
fn standard_encoding_decodes_per_annex_d() {
    // 0x27 quoteright, 0x60 quoteleft, 0xA4 fraction, 0xE1 AE in StandardEncoding.
    assert_eq!(
        extract("/StandardEncoding", "<27 60 A4 E1>", &[]),
        "\u{2019}\u{2018}\u{2044}Æ"
    );
}

#[test]
fn indirect_encoding_dictionary_is_resolved() {
    assert_eq!(
        extract("6 0 R", "(A)", &["<< /Differences [65 /B] >>"]),
        "B"
    );
}

#[test]
fn indirect_encoding_name_is_resolved() {
    assert_eq!(extract("6 0 R", "<8E>", &["/MacRomanEncoding"]), "é");
}

#[test]
fn an_encoding_with_an_indirect_differences_array_is_read() {
    assert_eq!(
        extract("<< /Differences 6 0 R >>", "(A)", &["[65 /H]"]),
        "H"
    );
}

#[test]
fn an_encoding_with_indirect_elements_in_its_differences_is_read() {
    let enc = "<< /Differences [6 0 R 7 0 R /I] >>";
    assert_eq!(extract(enc, "(AB)", &["65", "/H"]), "HI");
}

#[test]
fn an_indirect_base_encoding_is_read() {
    let enc = "<< /BaseEncoding 6 0 R >>";
    assert_eq!(extract(enc, "<8E>", &["/MacRomanEncoding"]), "é");
}

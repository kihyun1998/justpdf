//! Text extraction reads a Type0 font's codes through its embedded or
//! predefined encoding CMap: split by the codespace, widths looked up by CID,
//! ToUnicode by code.

#[path = "common/pdf.rs"]
mod pdf;
#[cfg(feature = "predefined-cmaps")]
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::PageText;
#[cfg(feature = "predefined-cmaps")]
use to_unicode::{IDENTITY, to_unicode_page};
use type0::{cid_font, cid_font_with, round, stream, type0_page};

fn placements(page: PageText) -> Vec<(String, f64, f64)> {
    page.chars
        .into_iter()
        .map(|c| (c.unicode, round(c.x), round(c.width)))
        .collect()
}

fn placed(
    cmap: &str,
    cid_entries: &str,
    shown: &str,
    to_unicode: Option<&str>,
) -> Vec<(String, f64, f64)> {
    let mut font = "/Encoding 6 0 R /DescendantFonts [7 0 R]".to_string();
    let mut objects = vec![
        stream("/Type /CMap /CMapName /Test", cmap),
        cid_font(cid_entries),
    ];
    if let Some(body) = to_unicode {
        font.push_str(" /ToUnicode 8 0 R");
        objects.push(stream("", body));
    }
    placements(type0_page(
        &font,
        &format!("10 100 Td <{shown}> Tj"),
        &objects,
    ))
}

const CODE_41_TO_CID_300: &str = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
     1 begincodespacerange <0000> <FFFF> endcodespacerange \
     1 begincidchar <0041> 300 endcidchar \
     endcmap CMapName currentdict /CMap defineresource pop end end";

#[test]
fn a_code_advances_by_the_width_of_the_cid_the_cmap_maps_it_to() {
    // <0041> is CID 300, 2000 units: 20 pt at 10 pt. The second <0041>
    // starts 20 pt after the first.
    let chars = placed(
        CODE_41_TO_CID_300,
        "/DW 1000 /W [300 [2000] 65 [500]]",
        "00410041",
        None,
    );
    let xs: Vec<(f64, f64)> = chars.into_iter().map(|c| (c.1, c.2)).collect();
    assert_eq!(xs, vec![(10.0, 20.0), (30.0, 20.0)]);
}

const MIXED: &str = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
     2 begincodespacerange <00> <7F> <8140> <9FFC> endcodespacerange \
     2 begincidrange <20> <7E> 1 <8140> <817E> 633 endcidrange \
     endcmap CMapName currentdict /CMap defineresource pop end end";

/// ToUnicode by code: <41> A, <42> B, <8140> 全.
const MIXED_TO_UNICODE: &str = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
     2 begincodespacerange <00> <7F> <8140> <9FFC> endcodespacerange \
     3 beginbfchar <41> <0041> <42> <0042> <8140> <5168> endbfchar \
     endcmap CMapName currentdict /CMap defineresource pop end end";

#[test]
fn mixed_one_and_two_byte_codes_split_by_the_codespace() {
    // A (CID 34, 500 units), <8140> (CID 633, 2000 units), B (CID 35, 1000 by /DW).
    let chars = placed(
        MIXED,
        "/DW 1000 /W [34 [500] 633 [2000]]",
        "41814042",
        Some(MIXED_TO_UNICODE),
    );
    assert_eq!(
        chars,
        vec![
            ("A".to_string(), 10.0, 5.0),
            ("全".to_string(), 15.0, 20.0),
            ("B".to_string(), 35.0, 10.0),
        ]
    );
}

#[test]
fn an_operand_nested_too_deep_costs_the_cmap_nothing_else() {
    let arrays = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
    let dicts = |n: usize| format!("{}null{}", "<</A ".repeat(n), ">>".repeat(n));
    let read = |before: &str, after: &str| {
        placed(
            &format!("{before} {MIXED} {after}"),
            "/DW 1000 /W [34 [500] 633 [2000]]",
            "41814042",
            Some(MIXED_TO_UNICODE),
        )
    };
    let whole = read("", "");
    assert_eq!(whole.len(), 3);
    for deep in [arrays(65), arrays(200), dicts(65), dicts(200)] {
        assert_eq!(read(&format!("/Deep {deep} def"), ""), whole, "{deep}");
        assert_eq!(read("", &format!("/Deep {deep} def")), whole, "{deep}");
    }
}

#[test]
fn identity_h_is_unchanged() {
    let chars = placed(
        "/Identity-H usecmap",
        "/DW 1000 /W [65 [500]]",
        "00410041",
        None,
    );
    let xs: Vec<f64> = chars.into_iter().map(|c| c.1).collect();
    assert_eq!(xs, vec![10.0, 15.0]);
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_predefined_cmap_splits_one_and_two_byte_codes() {
    let page = to_unicode_page(
        "90ms-RKSJ-H",
        "/DW 1000 /W [264 [500] 343 [500]]",
        "3 beginbfchar <41> <0041> <82A0> <3042> <B1> <FF71> endbfchar",
        "10 100 Td <4182A0B141> Tj",
    );
    assert_eq!(
        placements(page),
        vec![
            ("A".to_string(), 10.0, 5.0),
            ("あ".to_string(), 15.0, 10.0),
            ("ｱ".to_string(), 25.0, 5.0),
            ("A".to_string(), 30.0, 5.0),
        ]
    );
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_code_advances_by_the_width_of_the_cid_a_predefined_cmap_maps_it_to() {
    let page = to_unicode_page(
        "UniJIS-UCS2-H",
        "/DW 1000 /W [843 [500] 1125 [2000]]",
        IDENTITY,
        "10 100 Td <30424E9C3042> Tj",
    );
    assert_eq!(
        placements(page),
        vec![
            ("あ".to_string(), 10.0, 5.0),
            ("亜".to_string(), 15.0, 20.0),
            ("あ".to_string(), 35.0, 5.0),
        ]
    );
}

const JAPAN1: &str = "/CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 2 >>";

fn text_without_to_unicode(encoding: &str, system_info: &str, shown: &str) -> String {
    let page = type0_page(
        &format!("/Encoding /{encoding} /DescendantFonts [6 0 R]"),
        &format!("10 100 Td <{shown}> Tj"),
        &[cid_font_with(system_info)],
    );
    page.chars.into_iter().map(|c| c.unicode).collect()
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn without_to_unicode_a_cid_is_the_character_of_its_adobe_collection() {
    assert_eq!(
        text_without_to_unicode("Identity-H", JAPAN1, "04B004B104B2"),
        "一壱溢"
    );
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_collection_is_read_by_cid_whatever_cmap_gives_it() {
    assert_eq!(
        text_without_to_unicode("90ms-RKSJ-H", JAPAN1, "82A0B1"),
        "あｱ"
    );
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_cid_that_stands_for_several_characters_extracts_them_all() {
    assert_eq!(
        text_without_to_unicode("Identity-H", JAPAN1, "04B0208204B1"),
        "一財団法人壱"
    );
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn vertical_punctuation_is_the_character_horizontal_text_has() {
    assert_eq!(
        text_without_to_unicode("90ms-RKSJ-V", JAPAN1, "814181428143"),
        "、。，"
    );
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_one_byte_ascii_code_of_a_predefined_cmap_is_that_byte() {
    let shown = "433A5C617C627E63";
    for encoding in [
        "90ms-RKSJ-H",
        "90ms-RKSJ-V",
        "90msp-RKSJ-H",
        "90msp-RKSJ-V",
        "EUC-H",
        "Roman",
    ] {
        assert_eq!(
            text_without_to_unicode(encoding, JAPAN1, shown),
            r"C:\a|b~c",
            "{encoding}"
        );
    }
    for encoding in ["83pv-RKSJ-H", "90pv-RKSJ-H", "90pv-RKSJ-V"] {
        assert_eq!(
            text_without_to_unicode(encoding, JAPAN1, shown),
            "C:¥a|b~c",
            "{encoding}"
        );
    }
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_one_byte_code_that_is_not_ascii_is_the_character_of_its_cid() {
    for (encoding, shown, expected) in [
        ("Hankaku", "412060", "A  "),
        ("Hiragana", "26", "を"),
        ("Katakana", "21", "｡"),
        ("WP-Symbol", "21", "ⅸ"),
    ] {
        assert_eq!(
            text_without_to_unicode(encoding, JAPAN1, shown),
            expected,
            "{encoding}"
        );
    }
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn an_embedded_cmap_keeps_the_ascii_bytes_of_the_one_it_uses_but_not_those_it_maps() {
    let chars = type0_page(
        "/Encoding 6 0 R /DescendantFonts [7 0 R]",
        "10 100 Td <7C5C41> Tj",
        &[
            stream(
                "/Type /CMap /CMapName /Test /UseCMap /90msp-RKSJ-H",
                "1 begincidchar <41> 1200 endcidchar",
            ),
            cid_font_with(JAPAN1),
        ],
    )
    .chars;
    let text: String = chars.into_iter().map(|c| c.unicode).collect();
    assert_eq!(text, r"|\一");
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn to_unicode_wins_over_an_ascii_byte() {
    let page = type0_page(
        "/Encoding /90ms-RKSJ-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R",
        "10 100 Td <5C7C> Tj",
        &[
            cid_font_with(JAPAN1),
            stream("", "1 beginbfchar <5C> <00A5> endbfchar"),
        ],
    );
    assert_eq!(page.plain_text(), "¥|");
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn a_half_width_space_of_a_collection_parts_words() {
    let page = type0_page(
        "/Encoding /Identity-H /DescendantFonts [6 0 R]",
        "10 100 Td <0128012900E7012A012B> Tj",
        &[cid_font_with(&format!("{JAPAN1} /DW 500"))],
    );
    let words: Vec<&str> = page.lines[0]
        .words
        .iter()
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(words, ["ab", "cd"]);
    assert_eq!(page.plain_text(), "ab cd");
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn to_unicode_wins_over_the_collection_code_by_code() {
    let page = type0_page(
        "/Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 7 0 R",
        "10 100 Td <04B004B104B2> Tj",
        &[
            cid_font_with(JAPAN1),
            stream("", "1 beginbfchar <04B0> <0058> endbfchar"),
        ],
    );
    assert_eq!(page.plain_text(), "X壱溢");
}

#[cfg(feature = "predefined-cmaps")]
#[test]
fn an_indirect_system_info_and_its_indirect_entries_are_read() {
    let page = type0_page(
        "/Encoding /Identity-H /DescendantFonts [6 0 R]",
        "10 100 Td <04B004B104B2> Tj",
        &[
            cid_font_with("/CIDSystemInfo 7 0 R"),
            "<< /Registry 8 0 R /Ordering 9 0 R /Supplement 2 >>".to_string(),
            "(Adobe)".to_string(),
            "(Japan1)".to_string(),
        ],
    );
    assert_eq!(page.plain_text(), "一壱溢");
}

const AS_BYTES: &str = "\u{4}\u{FFFD}\u{4}\u{FFFD}\u{4}\u{FFFD}";

#[test]
fn without_a_known_collection_the_bytes_are_extracted() {
    for system_info in [
        "",
        "/CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>",
        "/CIDSystemInfo << /Registry (Adobe) /Ordering (Test) /Supplement 0 >>",
        "/CIDSystemInfo << /Registry (Test) /Ordering (Japan1) /Supplement 0 >>",
    ] {
        let text = text_without_to_unicode("Identity-H", system_info, "04B004B104B2");
        assert_eq!(text, AS_BYTES, "{system_info}");
    }
}

#[cfg(not(feature = "predefined-cmaps"))]
#[test]
fn without_the_bundled_cmaps_a_known_collection_extracts_the_bytes() {
    let text = text_without_to_unicode("Identity-H", JAPAN1, "04B004B104B2");
    assert_eq!(text, AS_BYTES);
}

#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::PageText;
use to_unicode::{IDENTITY, to_unicode_page};
use type0::round;

fn page(content: &str) -> PageText {
    marked_page("", content)
}

fn marked_page(metrics: &str, content: &str) -> PageText {
    let content = format!("72 700 Td {content}");
    to_unicode_page("Identity-H", metrics, IDENTITY, &content)
}

fn words(page: &PageText) -> Vec<&str> {
    page.lines
        .iter()
        .flat_map(|line| &line.words)
        .map(|word| word.text.as_str())
        .collect()
}

#[test]
fn words_set_apart_without_space_glyphs_are_split() {
    let page = page("/F2 10 Tf [(The) -250 (Transformer)] TJ");
    assert_eq!(words(&page), ["The", "Transformer"]);
    assert_eq!(page.plain_text(), "The Transformer");
}

#[test]
fn a_letter_spaced_hangul_or_han_word_stays_whole() {
    for (codes, text) in [("D55CAE00BB38", "한글문"), ("6F225B576587", "漢字文")] {
        let page = page(&format!("2 Tc <{codes}> Tj"));
        assert_eq!(words(&page), [text]);
    }
}

#[test]
fn a_glyph_of_several_characters_is_judged_by_its_last() {
    for (glyph, expected) in [
        ("00660069", &["fi", "A"][..]),
        ("AC000066", &["가f", "A"]),
        ("0066AC00", &["f가A"]),
    ] {
        let page = to_unicode_page(
            "Identity-H",
            "",
            &format!("2 beginbfchar <0001> <{glyph}> <0041> <0041> endbfchar"),
            "72 700 Td [<0001> -200 <0041>] TJ",
        );
        assert_eq!(words(&page), expected, "{glyph}");
    }
}

#[test]
fn a_backward_move_splits_a_word_only_from_0_8_em() {
    for (content, expected) in [
        ("/F2 10 Tf [(AV) 400 (AT)] TJ", &["AVAT"][..]),
        ("/F2 10 Tf [(AV) 790 (AT)] TJ", &["AVAT"]),
        ("/F2 10 Tf [(AV) 810 (AT)] TJ", &["AV", "AT"]),
        ("[<D55C> 790 <AE00>] TJ", &["한글"]),
        ("[<D55C> 810 <AE00>] TJ", &["한", "글"]),
    ] {
        assert_eq!(words(&page(content)), expected, "{content}");
    }
}

#[test]
fn a_forward_gap_splits_from_0_15_em_where_mupdf_adds_a_space_and_over_0_3_em_elsewhere() {
    for (first, narrow, wide) in [
        ("0041", 140, 160),
        ("06FF", 140, 160),
        ("0700", 290, 310),
        ("1FFF", 290, 310),
        ("2000", 140, 160),
        ("2013", 140, 160),
        ("20CF", 140, 160),
        ("20DD", 290, 310),
        ("AE00", 290, 310),
        ("6F22", 290, 310),
    ] {
        for (gap, count) in [(narrow, 1), (wide, 2)] {
            let content = format!("[<0041{first}> -{gap} <0042>] TJ");
            assert_eq!(words(&page(&content)).len(), count, "{content}");
        }
    }
}

#[test]
fn a_gap_of_exactly_0_15_em_or_0_8_em_backward_splits_and_one_of_0_3_em_after_hangul_does_not() {
    for (content, count) in [
        ("[<0041> -150 <0042>] TJ", 2),
        ("[<0041> 800 <0042>] TJ", 2),
        ("[<AE00> 800 <0042>] TJ", 2),
        ("[<AE00> -300 <0042>] TJ", 1),
    ] {
        assert_eq!(words(&page(content)).len(), count, "{content}");
    }
}

#[test]
fn the_gap_is_measured_in_the_font_size_of_the_character_before_it() {
    for (content, expected) in [
        ("/F2 20 Tf [(A) -125] TJ /F2 10 Tf (B) Tj", &["AB"][..]),
        ("/F2 10 Tf [(A) -250] TJ /F2 20 Tf (B) Tj", &["A", "B"]),
    ] {
        assert_eq!(words(&page(content)), expected, "{content}");
    }
}

#[test]
fn a_kern_leaves_the_word_whole() {
    assert_eq!(words(&page("/F2 10 Tf [(Tr) 50 (ans)] TJ")), ["Trans"]);
}

#[test]
fn text_at_font_size_zero_stays_whole() {
    assert_eq!(words(&page("/F2 0 Tf (Hello) Tj")), ["Hello"]);
}

fn boxes(page: &PageText) -> Vec<(&str, f64, f64)> {
    page.lines
        .iter()
        .flat_map(|line| &line.words)
        .map(|word| (word.text.as_str(), round(word.x), round(word.width)))
        .collect()
}

#[test]
fn a_space_glyph_set_apart_from_the_word_before_it_is_not_part_of_the_next_word() {
    let page = page("/F2 10 Tf [(a) -200 ( b)] TJ");
    assert_eq!(boxes(&page), [("a", 72.0, 6.0), ("b", 86.0, 6.0)]);
}

#[test]
fn a_word_after_a_space_glyph_starts_at_the_end_of_the_space_unless_it_is_over_0_3_em_away() {
    for (adjustment, x, width) in [
        ("-200", 84.0, 8.0),
        ("-400", 88.0, 6.0),
        ("200", 84.0, 4.0),
        ("400", 80.0, 6.0),
    ] {
        let content = format!("/F2 10 Tf [(a ) {adjustment} (b)] TJ");
        assert_eq!(
            boxes(&page(&content)),
            [("a", 72.0, 6.0), ("b", x, width)],
            "{content}"
        );
    }
}

#[test]
fn a_word_holds_every_character_drawn_back_over_it() {
    for (content, x, width) in [
        ("/F2 10 Tf [(AV) 400 (A)] TJ", 72.0, 14.0),
        ("/F2 10 Tf [(A) 790 (V)] TJ", 70.1, 7.9),
        ("/F2 10 Tf [(ABC) 700 (D) 700 (E)] TJ", 72.0, 18.0),
    ] {
        let page = page(content);
        let [(_, word_x, word_width)] = boxes(&page)[..] else {
            panic!("{content}: {:?}", boxes(&page))
        };
        assert_eq!((word_x, word_width), (x, width), "{content}");
    }
}

const MARKS_WITHOUT_ADVANCE: &str =
    "/DW 500 /W [769 770 0 1425 1469 0 1611 1631 0 8407 [0] 65056 [0]]";

#[test]
fn a_nonspacing_mark_drawn_over_a_letter_leaves_the_word_whole() {
    for (content, text) in [
        (
            "[<0063006100660065> 250 <0301> -250 <00740073>] TJ",
            "cafe\u{301}ts",
        ),
        (
            "[<0063006100660065> 160 <0301> -160 <00740073>] TJ",
            "cafe\u{301}ts",
        ),
        (
            "[<0063006100660065> 310 <0301> -310 <00740073>] TJ",
            "cafe\u{301}ts",
        ),
        (
            "[<05DD> 250 <05B7> -250 <05E9>] TJ",
            "\u{5DD}\u{5B7}\u{5E9}",
        ),
        (
            "[<05D0> -200 <05B0> 200 <05D1>] TJ",
            "\u{5D0}\u{5B0}\u{5D1}",
        ),
        (
            "[<0628> -200 <064E> 200 <062A>] TJ",
            "\u{628}\u{64E}\u{62A}",
        ),
        ("[<0301> -200 <0065>] TJ", "\u{301}e"),
        ("[<0061> -200 <20D7> 200 <0062>] TJ", "a\u{20D7}b"),
        ("[<0061> -200 <FE20> 200 <0062>] TJ", "a\u{FE20}b"),
        (
            "[<0061> 250 <0301> 0 <0302> -250 <0062>] TJ",
            "a\u{301}\u{302}b",
        ),
    ] {
        assert_eq!(
            words(&marked_page(MARKS_WITHOUT_ADVANCE, content)),
            [text],
            "{content}"
        );
    }
}

#[test]
fn a_nonspacing_mark_with_an_advance_leaves_the_word_whole() {
    for content in [
        "<0065030100740073> Tj",
        "[<0065> 250 <0301> 250 <00740073>] TJ",
    ] {
        assert_eq!(
            words(&marked_page("/DW 500", content)),
            ["e\u{301}ts"],
            "{content}"
        );
    }
}

#[test]
fn a_word_ending_in_a_nonspacing_mark_is_split_from_the_next_by_the_gap_after_its_letter() {
    for (content, expected) in [
        (
            "[<0065> 250 <0301> -390 <00740073>] TJ",
            &["e\u{301}ts"][..],
        ),
        (
            "[<0065> 250 <0301> -410 <00740073>] TJ",
            &["e\u{301}", "ts"],
        ),
        ("[<0061> -350 <0301> 100 <0065>] TJ", &["a", "\u{301}e"]),
        ("[<0061> -350 <0301> -200 <0065>] TJ", &["a", "\u{301}e"]),
        ("[<006100200301> 500 <0065>] TJ", &["a", "\u{301}e"]),
    ] {
        assert_eq!(
            words(&marked_page(MARKS_WITHOUT_ADVANCE, content)),
            expected,
            "{content}"
        );
    }
}

#[test]
fn a_ligature_kept_as_one_character_takes_the_narrow_gap_as_its_letters_do() {
    for (ligature, narrow, wide) in [
        ("FAFF", 290, 310),
        ("FB00", 140, 160),
        ("FB01", 140, 160),
        ("FB06", 140, 160),
        ("FB07", 290, 310),
    ] {
        for (gap, count) in [(narrow, 1), (wide, 2)] {
            let content = format!("[<0057{ligature}> -{gap} <00690073>] TJ");
            assert_eq!(words(&page(&content)).len(), count, "{content}");
        }
    }
}

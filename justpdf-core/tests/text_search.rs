#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/timeout.rs"]
mod timeout;
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;
#[path = "common/typeset.rs"]
mod typeset;
#[path = "common/vertical.rs"]
mod vertical;

use justpdf_core::text::PageText;
use justpdf_core::text::search::{
    SearchOptions, SearchResult, TextQuad, search_page, search_regex,
};
use timeout::within_10s;
use to_unicode::{IDENTITY, to_unicode_page};
use type0::round;
use typeset::{lines_at, page_of};
use vertical::vertical_page;

fn page_with(lines: &[&str]) -> PageText {
    page_of(&lines_at(60.0, 700.0, lines))
}

fn regex(page: &PageText, pattern: &str) -> Vec<String> {
    let options = SearchOptions {
        regex: true,
        ..Default::default()
    };
    texts(&search_page(page, pattern, &options))
}

fn texts(results: &[SearchResult]) -> Vec<String> {
    results.iter().map(|r| r.matched_text.clone()).collect()
}

fn found(page: &PageText, query: &str) -> Vec<(String, usize, usize)> {
    let [exact, case_insensitive, regex] =
        [(false, false), (true, false), (false, true)].map(|(case_insensitive, regex)| -> Vec<_> {
            let options = SearchOptions {
                case_insensitive,
                regex,
                ..Default::default()
            };
            search_page(page, query, &options)
                .into_iter()
                .map(|r| (r.matched_text, r.char_start, r.char_end))
                .collect()
        });
    assert_eq!(exact, case_insensitive, "{query}, case-insensitive");
    assert_eq!(exact, regex, "{query}, regex");
    exact
}

fn is_found(page: &PageText, query: &str) -> bool {
    match &found(page, query)[..] {
        [] => false,
        [(text, ..)] => {
            assert_eq!(text, query);
            true
        }
        more => panic!("{query}: {more:?}"),
    }
}

#[test]
fn a_space_is_found_where_extraction_starts_a_word_and_the_page_draws_none() {
    let page = page_of("/F2 10 Tf 72 700 Td [(we) -250 (propose) -250 (it)] TJ");
    assert_eq!(page.plain_text(), "we propose it");
    assert_eq!(found(&page, "we propose"), [("we propose".into(), 0, 9)]);
    assert!(!is_found(&page, "wepropose"));
    assert!(!is_found(&page, "we  propose"));
}

#[test]
fn a_line_end_is_a_space() {
    let page = page_with(&["we propose", "the model"]);
    assert_eq!(found(&page, "propose the"), [("propose the".into(), 3, 13)]);
    assert!(!is_found(&page, "proposethe"));
}

#[test]
fn a_drawn_space_at_a_line_end_or_a_word_gap_is_the_only_one() {
    for page in [
        page_with(&["we propose ", "the model"]),
        page_with(&["we propose", " the model"]),
        page_of("/F2 10 Tf 72 700 Td [(we propose ) -400 (the model)] TJ"),
        page_of("/F2 10 Tf 72 700 Td [(we propose) -400 ( the model)] TJ"),
    ] {
        assert!(is_found(&page, "propose the"));
        assert!(!is_found(&page, "propose  the"));
        assert!(!is_found(&page, "proposethe"));
    }
}

#[test]
fn a_space_that_begins_a_glyph_of_several_characters_is_the_only_one() {
    let page = to_unicode_page(
        "Identity-H",
        "/DW 600",
        "2 beginbfchar <0001> <0061> <0002> <00200062> endbfchar",
        "72 700 Td [<0001> -400 <0002>] TJ",
    );
    assert!(is_found(&page, "a b"));
}

#[test]
fn a_match_that_starts_or_ends_at_an_added_space_covers_drawn_characters_only() {
    let page = page_with(&["one", "two", "six"]);
    for query in [" two", "two ", " two "] {
        assert_eq!(found(&page, query), [("two".into(), 3, 6)], "{query:?}");
    }
    assert_eq!(found(&page, " "), []);
}

#[test]
fn a_word_split_by_a_hyphen_at_a_line_end_is_found_joined_and_with_the_hyphen() {
    for end in ["the represen-", "the represen- "] {
        let page = page_with(&[end, "tations are"]);
        let after = end.len() + 7;
        for query in ["representations", "represen-tations"] {
            assert_eq!(found(&page, query), [(query.into(), 4, after)], "{end:?}");
        }
        assert_eq!(
            found(&page, "tations"),
            [("tations".into(), end.len(), after)]
        );
        assert!(is_found(&page, "the representations are"));
        assert!(!is_found(&page, "represen tations"));
    }
}

#[test]
fn a_word_that_follows_the_line_end_after_a_space_and_a_gap_is_joined_too() {
    let page = page_of("/F2 10 Tf 72 700 Td (the represen-) Tj 0 -12 Td [( ) -400 (tations)] TJ");
    assert!(is_found(&page, "the representations"));
}

#[test]
fn a_word_split_by_a_soft_hyphen_is_found_joined() {
    let page = page_with(&["of 10\u{AD}", "20 Mac\u{AD}\u{AD}", "Book"]);
    assert!(is_found(&page, "of 1020 MacBook"));
    assert!(is_found(&page, "10\u{AD}20"));
}

#[test]
fn a_word_split_over_three_lines_is_found_joined() {
    let page = page_with(&["a rep-", "resen-", "tation"]);
    assert!(is_found(&page, "a representation"));
    assert!(is_found(&page, "a rep-resentation"));
    assert!(is_found(&page, "a represen-tation"));
}

#[test]
fn a_hyphen_extraction_keeps_is_not_passed_over() {
    let page = page_with(&["we will fine-", "tune a", "Fine-tune"]);
    assert!(page.plain_text().starts_with("we will fine-tune"));
    assert!(is_found(&page, "will fine-tune"));
    assert!(!is_found(&page, "will finetune"));

    let page = page_with(&["fine- ", "tune fine-tune"]);
    assert!(is_found(&page, "fine-tune fine"));
}

#[test]
fn the_spelling_of_a_word_split_twice_is_that_of_the_whole_word() {
    let page = page_with(&["a pre-", "train-", "ing pretrain-ing"]);
    assert!(page.plain_text().starts_with("a pretrain-ing"));
    assert!(is_found(&page, "a pretrain-ing"));
    assert!(!is_found(&page, "a pretraining"));
}

#[test]
fn no_space_is_added_after_a_hyphen_at_a_line_end() {
    for (lines, query) in [
        (["pages 10-", "20 only"], "10-20 only"),
        (["the R-", "CNN model"], "R-CNN"),
        (["the R\u{2010}", "CNN model"], "R\u{2010}CNN"),
    ] {
        let page = page_with(&lines);
        assert!(is_found(&page, query), "{query}");
        assert!(!is_found(&page, &query.replace(['-', '\u{2010}'], "- ")));
        assert!(!is_found(&page, &query.replace(['-', '\u{2010}'], "")));
    }
}

#[test]
fn a_hyphen_standing_alone_at_a_line_end_is_found_with_and_without_a_space_after_it() {
    for page in [
        page_with(&["a word -", "and another"]),
        page_with(&["-", "and"]),
        page_with(&["one", "-", "and"]),
        page_of("/F2 10 Tf 72 700 Td [(word) -400 (-)] TJ 0 -12 Td (and) Tj"),
    ] {
        assert!(is_found(&page, "- and"));
        assert!(is_found(&page, "-and"));
    }
}

#[test]
fn a_line_end_after_a_chinese_or_japanese_character_is_no_space() {
    for (first, second) in [
        ("漢字", "文書"),
        ("ひら", "がな"),
        ("カタ", "カナ"),
        ("人々", "の"),
        ("〇", "一"),
        ("ｶﾀ", "ｶﾅ"),
        ("漢", "word"),
    ] {
        let page = page_with(&[first, second]);
        assert!(is_found(&page, &format!("{first}{second}")), "{first}");
        assert!(!is_found(&page, &format!("{first} {second}")), "{first}");
    }
    assert!(is_found(&page_with(&["word", "漢"]), "word 漢"));
    let page = to_unicode_page(
        "Identity-H",
        "/DW 600",
        "2 beginbfchar <0001> <D842DFB7> <0002> <91CE> endbfchar",
        "72 700 Td <0001> Tj 0 -12 Td <0002> Tj",
    );
    assert!(is_found(&page, "\u{20BB7}野"));
    let gap = page_of("72 700 Td [<6F22> -400 <5B57>] TJ");
    assert!(is_found(&gap, "漢 字"));
}

#[test]
fn a_line_end_after_chinese_or_japanese_punctuation_is_no_space() {
    for (first, second) in [
        ("これは、", "それだ"),
        ("終わり。", "次は"),
        ("据说，", "然后"),
        ("「はい」", "と言う"),
        ("（注）", "本文"),
        ("〝引用〟", "である"),
        ("天\u{302D}", "地"),
        ("東京〰", "大阪"),
        ("漢〿", "字"),
        ("何！", "本当"),
        ("甲／", "乙"),
        ("注：", "本文"),
        ("甲＠", "乙"),
        ("甲［", "乙"),
        ("甲｀", "乙"),
        ("甲｛", "乙"),
        ("ｶﾀ･", "ｶﾅ"),
        ("漢字、", "word"),
    ] {
        let page = page_with(&[first, second]);
        assert!(is_found(&page, &format!("{first}{second}")), "{first}");
        assert!(!is_found(&page, &format!("{first} {second}")), "{first}");
    }
    assert!(is_found(&page_with(&["終わり。 ", "次"]), "。 次"));
}

#[test]
fn a_line_end_after_punctuation_of_other_scripts_or_a_fullwidth_letter_is_a_space() {
    for first in [
        "漢.",
        "漢,",
        "漢)",
        "漢”",
        "漢’",
        "漢…",
        "漢—",
        "漢０",
        "漢９",
        "漢Ａ",
        "漢Ｚ",
        "漢ａ",
        "漢ｚ",
        "한\u{302E}",
        "한\u{302F}",
    ] {
        let page = page_with(&[first, "字"]);
        assert!(is_found(&page, &format!("{first} 字")), "{first}");
        assert!(!is_found(&page, &format!("{first}字")), "{first}");
    }
}

#[test]
fn a_line_end_after_hangul_is_found_with_and_without_a_space() {
    let page = page_with(&["한글", "문서", "검색"]);
    for query in [
        "한글문서검색",
        "한글 문서 검색",
        "한글 문서검색",
        "한글문서 검색",
    ] {
        assert_eq!(found(&page, query), [(query.into(), 0, 6)]);
    }
    assert!(!is_found(&page_with(&["한글.", "문서"]), "한글.문서"));
    let gap = page_of("72 700 Td [<D55C> -400 <AE00>] TJ");
    assert!(is_found(&gap, "한 글"));
    assert!(!is_found(&gap, "한글"));
}

#[test]
fn a_line_end_after_marks_that_follow_hangul_is_found_with_and_without_a_space() {
    for (first, second) in [
        ("《책》", "문서"),
        ("「책」", "문서"),
        ("（책）", "문서"),
        ("책。", "문서"),
        ("책！", "문서"),
        ("책･", "문서"),
        ("「《책》」", "문서"),
        ("책》、", "word"),
        ("漢字책》", "字"),
    ] {
        let page = page_with(&[first, second]);
        assert!(is_found(&page, &format!("{first}{second}")), "{first}");
        assert!(is_found(&page, &format!("{first} {second}")), "{first}");
    }
    for (first, second) in [
        ("《書》", "문서"),
        ("책書》", "문서"),
        ("책の」", "문서"),
        ("책書", "문서"),
        ("책の", "문서"),
        ("책々", "문서"),
        ("책〇", "문서"),
        ("책ー", "문서"),
        ("》", "문서"),
    ] {
        let page = page_with(&[first, second]);
        assert!(is_found(&page, &format!("{first}{second}")), "{first}");
        assert!(!is_found(&page, &format!("{first} {second}")), "{first}");
    }
}

#[test]
fn a_regex_passes_over_what_a_plain_query_may_leave_out() {
    let page = page_with(&["한글", "문서 a"]);
    assert_eq!(regex(&page, "\\w+")[0], "한글문서");
    assert_eq!(regex(&page, "\\w{3,4}")[0], "한글문서");
    assert_eq!(regex(&page, "글\\s문"), ["글 문"]);
    assert_eq!(regex(&page, "글.*서"), ["글 문서"]);
    assert_eq!(regex(&page, "글.서"), ["글문서"]);
    assert_eq!(regex(&page, "글x*문"), ["글문"]);
    assert_eq!(regex(&page, "\\w+글"), ["한글"]);
    assert_eq!(regex(&page, "한{1,0}"), ["한"]);

    let page = page_with(&["the repres-", "entations are"]);
    assert_eq!(regex(&page, "repres.ntations"), ["representations"]);
    assert_eq!(regex(&page, "r\\w+s"), ["representations", "resentations"]);
}

#[test]
fn a_counted_repetition_passes_over_what_a_plain_query_may_leave_out() {
    let page = page_with(&["가나", "다라", "마"]);
    for (pattern, expected) in [
        ("가.{2}라", "가나다라"),
        ("가.{3}라", "가나 다라"),
        ("가.{2,3}마", "가나다라마"),
        ("나.{3}마", "나 다라마"),
        ("나.{4}마", "나 다라 마"),
        ("가.{1}다", "가나다"),
    ] {
        assert_eq!(regex(&page, pattern), [expected], "{pattern}");
    }
    assert_eq!(regex(&page, "나\\s?\\s+다"), ["나 다"]);
    assert!(regex(&page, "가.{4}라").is_empty());
    assert!(regex(&page, "가.{1}라").is_empty());

    let page = page_with(&["represen-", "tations"]);
    assert_eq!(regex(&page, "repres.{3}ations"), ["representations"]);
    assert_eq!(regex(&page, "repres.{4}ations"), ["represen-tations"]);
}

#[test]
fn a_repetition_that_ends_at_a_split_does_not_cover_its_hyphen() {
    let page = page_with(&["represen-", "tations"]);
    let options = SearchOptions {
        regex: true,
        ..Default::default()
    };
    let [result] = &search_page(&page, "represenx*", &options)[..] else {
        panic!("one match expected")
    };
    assert_eq!((result.char_start, result.char_end), (0, 8));
}

#[test]
fn a_regex_reads_what_follows_a_character_class() {
    for (text, pattern, expected) in [
        ("in 2017", "[0-9]+", &["2017", "017", "17", "7"][..]),
        ("Fig 3a", "[0-9][a-z]", &["3a"]),
        ("aab abd", "[ab]d", &["bd"]),
        ("aab abd", "[^a]d", &["bd"]),
        ("aab abd", "[ab]{2}", &["aa", "ab", "ab"]),
        ("aab abd", "a[b]?d", &["abd"]),
        ("aab abd", "a[b]*d", &["abd"]),
        ("a]b", "[\\]]b", &["]b"]),
        ("a]b", "[a]]", &["a]"]),
        ("cat dog", "[c]at|[d]og", &["cat", "dog"]),
    ] {
        assert_eq!(regex(&page_with(&[text]), pattern), expected, "{pattern}");
    }
    assert!(search_regex(&[], "[a]\\").is_err());
    assert!(search_regex(&[], "[a]{").is_err());
}

#[test]
fn an_unterminated_character_class_ends_with_the_pattern() {
    let page = page_with(&["ab-["]);
    for (pattern, expected) in [
        ("[ab", &["a", "b"][..]),
        ("[a-", &["a", "-"]),
        ("a[b", &["ab"]),
        ("[^ab", &["-", "["]),
        ("[^", &["a", "b", "-", "["]),
        ("[", &[]),
        ("a[", &[]),
        ("[\\", &[]),
    ] {
        assert_eq!(regex(&page, pattern), expected, "{pattern}");
    }
}

#[test]
fn a_regex_over_many_line_ends_after_hangul_ends_in_reasonable_time() {
    let page = page_with(&["가"; 60]);
    let dots = ".".repeat(50) + "X";
    for pattern in [dots.as_str(), ".{50}X", ".{20,50}X", ".*.*X"] {
        let (page, pattern) = (page.clone(), pattern.to_string());
        assert!(within_10s("the search", move || regex(&page, &pattern)).is_empty());
    }
    let page = page_with(&["가"; 400]);
    assert!(within_10s("the search", move || regex(&page, ".*X")).is_empty());
}

const LIGATURE: &str = "1 beginbfchar <0001> <006600660069> endbfchar \
     1 beginbfrange <0020> <007E> <0020> endbfrange";

#[test]
fn a_match_inside_a_ligature_covers_the_whole_glyph_once() {
    let page = to_unicode_page(
        "Identity-H",
        "/DW 600",
        LIGATURE,
        "72 700 Td <006F000100630065> Tj",
    );
    for (query, expected) in [
        ("off", ("offi", 0, 2)),
        ("f", ("ffi", 1, 2)),
        ("i", ("ffi", 1, 2)),
        ("fic", ("ffic", 1, 3)),
        ("ffi", ("ffi", 1, 2)),
        ("ce", ("ce", 2, 4)),
    ] {
        let (text, start, end) = expected;
        assert_eq!(found(&page, query), [(text.into(), start, end)], "{query}");
    }
}

fn edges(quad: TextQuad) -> [f64; 4] {
    [quad.x0, quad.y0, quad.x1, quad.y1].map(round)
}

fn boxes(page: &PageText, query: &str) -> Vec<[f64; 4]> {
    let [result] = &search_page(page, query, &SearchOptions::default())[..] else {
        panic!("{query}: one match expected")
    };
    let quads: Vec<_> = result.quads.iter().copied().map(edges).collect();
    let all = quads.iter().copied().reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    });
    assert_eq!(Some(edges(result.quad)), all, "{query}");
    quads
}

#[test]
fn a_match_has_a_box_for_each_line_it_covers() {
    let page = page_with(&["we propose", "the", "model it"]);
    assert_eq!(boxes(&page, "the"), [[60.0, 688.0, 78.0, 698.0]]);
    assert_eq!(
        boxes(&page, "propose the mo"),
        [
            [78.0, 700.0, 120.0, 710.0],
            [60.0, 688.0, 78.0, 698.0],
            [60.0, 676.0, 72.0, 686.0],
        ]
    );
}

#[test]
fn a_word_gap_does_not_end_the_box_of_a_line() {
    let page = page_of("/F2 10 Tf 72 700 Td [(ab) -1000 (cd)] TJ");
    assert_eq!(boxes(&page, "b c"), [[78.0, 700.0, 100.0, 710.0]]);
}

#[test]
fn a_vertical_match_is_as_wide_as_its_glyphs() {
    for (metrics, x0, x1) in [
        ("/W [19968 [500]]", 297.5, 302.5),
        ("/W2 [19968 [-500 500 880]]", 295.0, 305.0),
    ] {
        let page = vertical_page(metrics, "300 700 Td <4E00> Tj");
        assert_eq!(boxes(&page, "一"), [[x0, 691.2, x1, 701.2]], "{metrics}");
    }
}

#[test]
fn a_vertical_match_has_a_box_for_each_column_it_covers() {
    let page = vertical_page("", "300 700 Td <4E004E8C4E09> Tj -20 0 Td <56DB4E94> Tj");
    assert_eq!(
        boxes(&page, "二三四"),
        [[295.0, 671.2, 305.0, 691.2], [275.0, 691.2, 285.0, 701.2]]
    );
}

#[test]
fn a_match_in_turned_mirrored_or_slanted_text_is_boxed_where_it_is_drawn() {
    for (matrix, expected) in [
        ("12 0 0 12 300 400", [343.2, 400.0, 379.2, 412.0]),
        ("0 12 -12 0 300 400", [288.0, 443.2, 300.0, 479.2]),
        ("-12 0 0 -12 300 400", [220.8, 388.0, 256.8, 400.0]),
        ("0 -12 12 0 300 400", [300.0, 320.8, 312.0, 356.8]),
        ("-12 0 0 12 300 400", [220.8, 400.0, 256.8, 412.0]),
        ("12 0 0 -12 300 400", [343.2, 388.0, 379.2, 400.0]),
        ("12 0 4 12 300 400", [343.2, 400.0, 383.2, 412.0]),
    ] {
        let page = page_of(&format!("/F2 1 Tf {matrix} Tm (Hello World) Tj"));
        assert_eq!(boxes(&page, "World"), [expected], "{matrix}");
        assert!(is_found(&page, "Hello World"), "{matrix}");
    }
}

#[test]
fn a_character_has_the_box_it_is_drawn_in() {
    let page = page_of("/F2 1 Tf 0 12 -12 0 300 400 Tm (AB) Tj");
    let quads: Vec<_> = page.chars.iter().map(|c| edges(c.quad)).collect();
    assert_eq!(
        quads,
        [[288.0, 400.0, 300.0, 407.2], [288.0, 407.2, 300.0, 414.4]]
    );
}

#[test]
fn word_gaps_and_line_ends_are_found_in_turned_text_too() {
    for (matrix, next_line) in [
        ("0 12 -12 0 300 400", "0 12 -12 0 314 400"),
        ("-12 0 0 -12 300 400", "-12 0 0 -12 300 414"),
        ("-12 0 0 12 300 400", "-12 0 0 12 300 386"),
        ("8.4 8.4 -8.4 8.4 300 400", "8.4 8.4 -8.4 8.4 310 390"),
    ] {
        let page = page_of(&format!(
            "/F2 1 Tf {matrix} Tm [(some) -300 (exam-)] TJ {next_line} Tm (ples here) Tj"
        ));
        for query in ["some examples here", "some exam-ples"] {
            assert!(is_found(&page, query), "{matrix}: {query}");
        }
        assert!(!is_found(&page, "someexam"), "{matrix}");
        assert_eq!(boxes(&page, "some ex").len(), 1, "{matrix}");
        assert_eq!(boxes(&page, "examples").len(), 2, "{matrix}");
    }
}

const TURNED: [&str; 9] = [
    "0 1 -1 0 300 400",
    "-1 0 0 -1 300 400",
    "0 -1 1 0 300 400",
    "-1 0 0 1 300 400",
    "1 0 0 -1 300 400",
    "0.6 0.8 -0.8 0.6 300 400",
    "-0.6 0.8 -0.8 -0.6 300 400",
    "0.6 -0.8 0.8 0.6 300 400",
    "-0.6 -0.8 -0.8 0.6 300 400",
];

#[test]
fn a_gap_after_a_turned_word_of_one_letter_does_not_end_the_line() {
    for matrix in TURNED {
        for (words, query) in [
            ("(A) -400 (big) -400 (cat)", "A big"),
            ("(1) -400 (2) -400 (3)", "1 2 3"),
            ("(-) -400 (5)", "- 5"),
        ] {
            let page = page_of(&format!("/F2 10 Tf {matrix} Tm [{words}] TJ"));
            assert_eq!(boxes(&page, query).len(), 1, "{matrix}: {query}");
            assert!(!is_found(&page, &query.replace(' ', "")), "{matrix}");
        }
    }
}

fn turned_kanji(content: &str) -> PageText {
    to_unicode_page("Identity-H", "/DW 1000", IDENTITY, content)
}

#[test]
fn a_gap_after_one_turned_kanji_is_a_space_and_a_line_end_is_none() {
    for matrix in TURNED {
        let gap = turned_kanji(&format!("{matrix} Tm [<6F22> -600 <5B57>] TJ"));
        assert_eq!(boxes(&gap, "漢 字").len(), 1, "{matrix}");
        assert!(!is_found(&gap, "漢字"), "{matrix}");

        let lines = turned_kanji(&format!("{matrix} Tm 14 TL <6F22> Tj T* <5B57> Tj"));
        assert_eq!(boxes(&lines, "漢字").len(), 2, "{matrix}");
        assert!(!is_found(&lines, "漢 字"), "{matrix}");
    }
}

#[test]
fn upright_text_is_never_joined_as_turned_text_is() {
    let upright = "1 0 0 1 300 400";
    let turned = "0 1 -1 0 300 400";
    for (first, second) in [
        (upright, "1 0 0 1 300 406"),
        (turned, "1 0 0 1 300 406"),
        (upright, "0 1 -1 0 300 406"),
    ] {
        let page = page_of(&format!("/F2 10 Tf {first} Tm (A) Tj {second} Tm (B) Tj"));
        assert!(is_found(&page, "A B"), "{first}, {second}");
        assert!(!is_found(&page, "AB"), "{first}, {second}");
    }
}

#[test]
fn a_mark_drawn_over_a_turned_letter_leaves_the_word_whole() {
    let page = to_unicode_page(
        "Identity-H",
        "/DW 600 /W [769 [0]]",
        IDENTITY,
        "0 1 -1 0 300 400 Tm [<0065> 600 <0301> -600 <0074>] TJ",
    );
    assert!(is_found(&page, "e\u{301}t"));
}

#[test]
fn a_turned_letter_drawn_twice_in_one_place_does_not_end_the_line() {
    let page = page_of("/F2 10 Tf 0 1 -1 0 300 400 Tm [(ab) 600 (b) -400 (c)] TJ");
    assert_eq!(boxes(&page, "b c"), [[290.0, 406.0, 300.0, 422.0]]);
}

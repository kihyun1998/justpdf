#[path = "common/lines.rs"]
mod lines;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/timeout.rs"]
mod timeout;
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::PageText;
use lines::line_texts;
use timeout::within_10s;
use to_unicode::{IDENTITY, to_unicode_page};
use type0::round;

const LEFT: [&str; 5] = [
    "apples grow on old trees",
    "bears sleep in the cold",
    "crows steal all the corn",
    "deer cross the wide road",
    "eagles watch from above",
];
const RIGHT: [&str; 5] = [
    "first we take the bread",
    "gently cut it into two",
    "hold the knife with care",
    "invite a friend to lunch",
    "just add some salt to it",
];

fn courier(size: f64, x: f64, y: f64, text: &str) -> String {
    format!("/F2 {size} Tf 1 0 0 1 {x} {y} Tm ({text}) Tj ")
}

fn column(x: f64, top: f64, lines: &[&str]) -> String {
    column_of_size(10.0, x, top, lines)
}

fn column_of_size(size: f64, x: f64, top: f64, lines: &[&str]) -> String {
    (0..)
        .zip(lines)
        .map(|(i, text)| courier(size, x, top - 12.0 * f64::from(i), text))
        .collect()
}

fn page_of(content: &str) -> PageText {
    to_unicode_page("Identity-H", "", IDENTITY, content)
}

fn block_texts(page: &PageText) -> Vec<&str> {
    page.blocks.iter().map(|b| b.text.as_str()).collect()
}

fn joined_rows(left: &[&str], right: &[&str]) -> Vec<String> {
    left.iter()
        .zip(right)
        .map(|(l, r)| format!("{l} {r}"))
        .collect()
}

#[test]
fn two_columns_on_shared_baselines_are_read_one_after_the_other() {
    let page = page_of(&(column(60.0, 700.0, &LEFT) + &column(300.0, 700.0, &RIGHT)));

    assert_eq!(block_texts(&page), [LEFT.join("\n"), RIGHT.join("\n")]);
    let by_row: Vec<_> = LEFT.iter().zip(RIGHT).flat_map(|(l, r)| [*l, r]).collect();
    assert_eq!(line_texts(&page), by_row);
    assert_eq!(
        (round(page.lines[1].x), round(page.lines[1].y)),
        (300.0, 700.0)
    );
    assert_eq!(page.lines[1].words.len(), 5);
}

#[test]
fn a_line_across_the_gutter_ends_the_columns_above_it() {
    let title = "a title that runs across both of the columns";
    let caption = "a caption that runs across both of the columns";
    let page = page_of(
        &[
            courier(10.0, 60.0, 712.0, title),
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
            courier(10.0, 60.0, 640.0, caption),
            column(60.0, 628.0, &RIGHT),
            column(300.0, 628.0, &LEFT),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [
            title,
            &LEFT.join("\n"),
            &RIGHT.join("\n"),
            caption,
            &RIGHT.join("\n"),
            &LEFT.join("\n"),
        ]
    );
}

#[test]
fn three_columns_are_read_left_to_right() {
    let third = [
        "kites fly over the hill",
        "lamps burn late at night",
        "maps show the way to go",
        "nets catch all the fish",
        "owls hunt when it is dark",
    ];
    let page = page_of(
        &[
            column(30.0, 700.0, &LEFT),
            column(210.0, 700.0, &RIGHT),
            column(390.0, 700.0, &third),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [LEFT.join("\n"), RIGHT.join("\n"), third.join("\n")]
    );
}

#[test]
fn columns_of_a_script_written_without_spaces_are_body_text() {
    let ideographs = |x: u32, from: u32| -> String {
        (0..5)
            .map(|row| {
                let codes: String = (0..12)
                    .map(|i| format!("{:04X}", from + 12 * row + i))
                    .collect();
                format!("/F1 10 Tf 1 0 0 1 {x} {} Tm <{codes}> Tj ", 700 - 12 * row)
            })
            .collect()
    };
    let text = |from: u32| -> String {
        let rows: Vec<String> = (0..5)
            .map(|row| {
                (0..12)
                    .map(|i| char::from_u32(from + 12 * row + i).unwrap())
                    .collect()
            })
            .collect();
        rows.join("\n")
    };
    let page = page_of(&(ideographs(60, 0x4E00) + &ideographs(300, 0x5000)));
    assert_eq!(block_texts(&page), [text(0x4E00), text(0x5000)]);
}

#[test]
fn a_paragraph_indent_and_line_numbers_in_the_margins_leave_the_columns_whole() {
    let numbers = ["1", "2", "3", "4", "5"];
    let page = page_of(
        &[
            column(30.0, 700.0, &numbers),
            column(60.0, 700.0, &LEFT),
            courier(10.0, 310.0, 700.0, RIGHT[0]),
            column(300.0, 688.0, &RIGHT[1..]),
            column(500.0, 700.0, &numbers),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [
            joined_rows(&numbers, &LEFT).join("\n"),
            joined_rows(&RIGHT, &numbers).join("\n"),
        ]
    );
}

#[test]
fn a_quotation_set_in_from_the_column_does_not_cut_it() {
    let lines = |texts: [&'static str; 5], count| texts.into_iter().cycle().take(count).collect();
    let left: Vec<_> = lines(LEFT, 11);
    for flush in [5, 6] {
        let body: Vec<_> = lines(RIGHT, flush);
        let quotation: Vec<_> = lines(RIGHT, 11 - flush);
        let page = page_of(
            &[
                column(60.0, 700.0, &left),
                column(300.0, 700.0, &body),
                column(310.0, 700.0 - 12.0 * flush as f64, &quotation),
            ]
            .concat(),
        );
        let right = [body, quotation].concat();
        assert_eq!(block_texts(&page), [left.join("\n"), right.join("\n")]);
    }
}

#[test]
fn a_word_drawn_over_a_longer_one_opens_no_gutter_behind_it() {
    let long = "a-heading-without-a-space-that-crosses-the-gutter";
    let page = page_of(
        &[
            courier(10.0, 60.0, 712.0, long),
            courier(10.0, 66.0, 712.0, "x"),
            courier(10.0, 360.0, 712.0, "end"),
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
        ]
        .concat(),
    );
    assert_eq!(page.lines[0].text, format!("{long} x end"));
    assert_eq!(page.blocks.len(), 3);
}

#[test]
fn every_stretch_of_columns_down_a_long_page_is_split() {
    let across = "a heading that runs across both of the columns";
    let stretches = 20;
    let content: String = (0..stretches)
        .map(|i| {
            let top = 2000.0 - 72.0 * f64::from(i);
            [
                courier(10.0, 60.0, top, across),
                column(60.0, top - 12.0, &LEFT),
                column(300.0, top - 12.0, &RIGHT),
            ]
            .concat()
        })
        .collect();
    let stretch = [across.to_string(), LEFT.join("\n"), RIGHT.join("\n")];
    let expected: Vec<_> = (0..stretches).flat_map(|_| stretch.clone()).collect();
    assert_eq!(block_texts(&page_of(&content)), expected);
}

#[test]
fn a_gap_of_nine_tenths_of_an_em_separates_columns() {
    let left_end = 60.0 + 24.0 * 6.0;
    for (gap, blocks) in [(9.1, 2), (8.9, 1)] {
        let page = page_of(&(column(60.0, 700.0, &LEFT) + &column(left_end + gap, 700.0, &RIGHT)));
        assert_eq!(page.blocks.len(), blocks, "{gap}");
    }
}

#[test]
fn a_column_has_two_fifths_of_its_lines_full() {
    for (short_lines, blocks) in [(7, 2), (8, 1)] {
        let left: Vec<_> = LEFT.into_iter().cycle().take(5 + short_lines).collect();
        let right: Vec<_> = RIGHT
            .into_iter()
            .chain(["and so on"; 8])
            .take(5 + short_lines)
            .collect();
        let page = page_of(&(column(60.0, 700.0, &left) + &column(300.0, 700.0, &right)));
        assert_eq!(page.blocks.len(), blocks, "{short_lines}");
    }
}

#[test]
fn a_table_row_stays_one_line() {
    let numbers = ["11.5", "22.5", "33.5", "44.5", "55.5"];
    let years = [
        "2021 2022 2023 2024 2025",
        "2121 2122 2123 2124 2125",
        "2221 2222 2223 2224 2225",
        "2321 2322 2323 2324 2325",
        "2421 2422 2423 2424 2425",
    ];
    let short_phrases = [
        "an old oak",
        "a new car",
        "the red hat",
        "a big dog",
        "one two six",
    ];
    let two_words = [
        "constituency parsing",
        "coreference resolution",
        "sentiment classifiers",
        "paraphrase generation",
        "translation candidates",
    ];
    for cells in [numbers, years, short_phrases, two_words] {
        for (left, right) in [(LEFT, cells), (cells, RIGHT)] {
            let page = page_of(&(column(60.0, 700.0, &left) + &column(300.0, 700.0, &right)));
            let rows = joined_rows(&left, &right);
            assert_eq!(line_texts(&page), rows);
            assert_eq!(block_texts(&page), [rows.join("\n")]);
        }
    }
}

const TABLE: &str = "alpha 11.5 22.5 33.5\nbeta 12.5 23.5 34.5\ngamma 13.5 24.5 35.5";

fn table(top: f64) -> String {
    [
        column(60.0, top, &["alpha", "beta", "gamma"]),
        column(140.0, top, &["11.5", "12.5", "13.5"]),
        column(310.0, top, &["22.5", "23.5", "24.5"]),
        column(390.0, top, &["33.5", "34.5", "35.5"]),
    ]
    .concat()
}

fn columns(top: f64) -> String {
    column(60.0, top, &LEFT) + &column(300.0, top, &RIGHT)
}

#[test]
fn a_table_or_a_page_header_set_apart_from_the_columns_stays_whole() {
    let header = |y| courier(10.0, 60.0, y, "One, on the fruit") + &courier(10.0, 420.0, y, "47");
    let (left, right) = (&*LEFT.join("\n"), &*RIGHT.join("\n"));
    for (content, blocks) in [
        (
            header(760.0) + &columns(700.0) + &table(620.0),
            vec!["One, on the fruit 47", left, right, TABLE],
        ),
        (
            table(760.0) + &columns(700.0) + &header(620.0),
            vec![TABLE, left, right, "One, on the fruit 47"],
        ),
        (
            courier(10.0, 60.0, 790.0, "Table 1") + &table(760.0) + &columns(700.0),
            vec!["Table 1", TABLE, left, right],
        ),
        (
            columns(700.0) + &table(620.0) + &courier(10.0, 420.0, 560.0, "47"),
            vec![left, right, TABLE, "47"],
        ),
    ] {
        assert_eq!(block_texts(&page_of(&content)), blocks);
    }
}

#[test]
fn formulas_of_each_column_on_baselines_of_their_own_are_no_table() {
    let page = page_of(
        &[
            columns(700.0),
            courier(10.0, 60.0, 620.0, "a = 1"),
            courier(10.0, 60.0, 602.0, "c = 2"),
            courier(10.0, 300.0, 620.0, "e = 3"),
            courier(10.0, 300.0, 608.0, "g = 4"),
            courier(10.0, 300.0, 602.0, "i = 5"),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [
            &*LEFT.join("\n"),
            "a = 1\nc = 2",
            &RIGHT.join("\n"),
            "e = 3\ng = 4\ni = 5",
        ]
    );
}

#[test]
fn line_numbers_on_baselines_of_their_own_do_not_hide_the_columns() {
    let numbers = ["1", "2", "3", "4", "5"];
    let page = page_of(&(column(30.0, 694.0, &numbers) + &columns(700.0)));
    let numbered: Vec<_> = LEFT
        .iter()
        .zip(numbers)
        .flat_map(|(l, n)| [*l, n])
        .collect();
    assert_eq!(block_texts(&page), [numbered.join("\n"), RIGHT.join("\n")]);
}

#[test]
fn a_row_is_kept_whole_only_more_than_two_ems_from_the_columns() {
    let end = [
        LEFT.join("\n") + "\nthe end",
        RIGHT.join("\n") + "\nso be it",
    ];
    let columns = [LEFT.join("\n"), RIGHT.join("\n")];
    for (gap, blocks) in [
        (12.0, end.to_vec()),
        (19.9, end.to_vec()),
        (
            20.1,
            [&columns[..], &["the end so be it".to_string()]].concat(),
        ),
    ] {
        let last = 652.0 - gap;
        let page = page_of(
            &[
                column(60.0, 700.0, &LEFT),
                column(300.0, 700.0, &RIGHT),
                courier(10.0, 60.0, last, "the end"),
                courier(10.0, 300.0, last, "so be it"),
            ]
            .concat(),
        );
        assert_eq!(block_texts(&page), blocks, "{gap}");
    }
}

#[test]
fn how_far_a_row_is_set_apart_is_measured_in_the_larger_of_the_two_sizes() {
    let page = page_of(
        &[
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
            courier(6.0, 60.0, 637.0, "the end"),
            courier(6.0, 300.0, 637.0, "so be it"),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [
            LEFT.join("\n") + "\nthe end",
            RIGHT.join("\n") + "\nso be it"
        ]
    );
}

#[test]
fn a_heading_over_one_column_alone_is_read_with_that_column() {
    let page = page_of(
        &[
            courier(10.0, 300.0, 730.0, "Results"),
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [&LEFT.join("\n"), "Results", &RIGHT.join("\n")]
    );
}

#[test]
fn formulas_set_in_from_a_column_stay_in_their_place_in_it() {
    let formulas = ["a = b + c", "d = e + f"];
    let with_formulas = |x: f64, lines: &[&str]| {
        [
            column(x, 700.0, lines),
            column(x + 120.0, 640.0, &formulas),
            column(x, 616.0, lines),
        ]
        .concat()
    };
    let page = page_of(&(with_formulas(60.0, &LEFT) + &with_formulas(300.0, &RIGHT)));
    let read = |lines: &[&str]| [lines, &formulas, lines].concat().join("\n");
    assert_eq!(block_texts(&page), [read(&LEFT), read(&RIGHT)]);
}

#[test]
fn paragraphs_set_apart_on_both_sides_stay_in_their_columns() {
    let page = page_of(
        &[
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
            column(60.0, 620.0, &RIGHT[..2]),
            column(300.0, 620.0, &LEFT[..2]),
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        [
            LEFT.join("\n"),
            RIGHT[..2].join("\n"),
            RIGHT.join("\n"),
            LEFT[..2].join("\n"),
        ]
    );
}

#[test]
fn short_columns_on_a_page_with_a_gutter_are_grouped_by_where_lines_start() {
    let page = page_of(
        &[
            column(60.0, 700.0, &LEFT),
            column(300.0, 700.0, &RIGHT),
            courier(
                10.0,
                70.0,
                632.0,
                "a heading set in from both of the margins",
            ),
            column(60.0, 614.0, &RIGHT[..4]),
            column(300.0, 620.0, &LEFT[..4]),
        ]
        .concat(),
    );
    let blocks = block_texts(&page);
    assert_eq!(blocks[..2], [LEFT.join("\n"), RIGHT.join("\n")]);
    assert!(blocks[2].ends_with(&RIGHT[..4].join("\n")), "{blocks:?}");
    assert_eq!(blocks[3], LEFT[..4].join("\n"));
}

#[test]
fn lines_that_share_no_left_edge_are_not_a_column() {
    let staggered: String = [300.0, 320.0, 340.0, 360.0, 380.0]
        .into_iter()
        .zip(RIGHT)
        .zip([700.0, 688.0, 676.0, 664.0, 652.0])
        .map(|((x, text), y)| courier(10.0, x, y, text))
        .collect();
    let page = page_of(&(column(60.0, 700.0, &LEFT) + &staggered));
    assert_eq!(line_texts(&page), joined_rows(&LEFT, &RIGHT));
}

#[test]
fn figure_labels_beside_a_column_stay_in_its_lines() {
    let labels = ["label a", "label b", "label c", "label d", "label e"];
    let small = column_of_size(6.0, 60.0, 700.0, &labels);
    let page = page_of(&(small + &column(300.0, 700.0, &RIGHT)));
    assert_eq!(line_texts(&page), joined_rows(&labels, &RIGHT));
}

#[test]
fn fewer_than_five_lines_beside_each_other_are_grouped_by_where_lines_start() {
    let (left, right) = (&LEFT[..4], &RIGHT[..4]);
    let shared = page_of(&(column(60.0, 700.0, left) + &column(300.0, 700.0, right)));
    let rows = joined_rows(left, right);
    assert_eq!(line_texts(&shared), rows);
    assert_eq!(block_texts(&shared), [rows.join("\n")]);

    let apart = page_of(&(column(60.0, 694.0, left) + &column(300.0, 700.0, right)));
    assert_eq!(block_texts(&apart), [left.join("\n"), right.join("\n")]);
}

#[test]
fn vertical_columns_beside_split_lines_follow_them_and_merge_by_top_edge() {
    let page = to_unicode_page(
        "Identity-V",
        "",
        IDENTITY,
        &[
            "/F1 10 Tf 1 0 0 1 550 760 Tm <4E004E8C> Tj ",
            &column(60.0, 700.0, &LEFT),
            &column(300.0, 700.0, &RIGHT),
            "/F1 10 Tf 1 0 0 1 500 500 Tm <4E09> Tj ",
        ]
        .concat(),
    );
    assert_eq!(
        block_texts(&page),
        ["一二", &LEFT.join("\n"), &RIGHT.join("\n"), "三"]
    );
    assert_eq!(line_texts(&page)[9..], [RIGHT[4], "一二", "三"]);
}

#[test]
fn a_page_of_very_many_line_starts_is_extracted_in_bounded_time() {
    let content: String = (0..10_000)
        .map(|i| {
            let y = 12.0 * f64::from(10_000 - i);
            let x = f64::from(i * 7919 % 10_000);
            courier(10.0, x, y, "a b c d") + &courier(10.0, 30_000.0 + x, y, "e f g h")
        })
        .collect();
    let lines = within_10s("the page", move || page_of(&content).lines.len());
    assert_eq!(lines, 10_000);
}

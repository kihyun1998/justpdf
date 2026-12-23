#[path = "common/ccitt.rs"]
mod ccitt;
#[path = "common/fixture.rs"]
mod fixture;
#[path = "common/timeout.rs"]
mod timeout;

use ccitt::TWO_G3_LINES;
use fixture::fixture;
use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::stream::decode_stream;
use timeout::within_10s;

fn ccitt_dict(parms: &[(&[u8], PdfObject)]) -> PdfDict {
    let mut p = PdfDict::new();
    for (key, value) in parms {
        p.insert(key.to_vec(), value.clone());
    }
    let mut d = PdfDict::new();
    d.insert(
        b"Filter".to_vec(),
        PdfObject::Name(b"CCITTFaxDecode".to_vec()),
    );
    d.insert(b"DecodeParms".to_vec(), PdfObject::Dict(p));
    d
}

fn int(n: i64) -> PdfObject {
    PdfObject::Integer(n)
}

fn decode_within_10s(data: &[u8], dict: PdfDict) -> justpdf_core::Result<Vec<u8>> {
    let data = data.to_vec();
    within_10s("decode_stream", move || decode_stream(&data, &dict))
}

fn bits(code: &str) -> Vec<u8> {
    code.as_bytes()
        .chunks(8)
        .map(|byte| {
            byte.iter()
                .chain(std::iter::repeat(&b'0'))
                .take(8)
                .fold(0u8, |acc, &bit| acc << 1 | (bit - b'0'))
        })
        .collect()
}

fn pixels(row: &str) -> Vec<u8> {
    row.bytes()
        .map(|bit| if bit == b'1' { 0xFF } else { 0x00 })
        .collect()
}

const EOL: &str = "000000000001";
const WHITE_4_BLACK_4: &str = "1011011";
const HALF_BLACK: [u8; 8] = [0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00];
const WHITE_2_BLACK_2: &str = "011111";
const BLACK_2_AT_2: [u8; 8] = [0xFF, 0xFF, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
const HORIZONTAL: &str = "001";

#[test]
fn no_data_decodes_to_no_lines_whatever_rows_says() {
    let dict = ccitt_dict(&[
        (b"K", int(-1)),
        (b"Columns", int(20_000)),
        (b"Rows", int(20_000)),
    ]);
    let started = std::time::Instant::now();
    let out = decode_within_10s(&[], dict).unwrap();
    assert!(out.is_empty(), "{} bytes", out.len());
    assert!(started.elapsed().as_secs() < 1, "{:?}", started.elapsed());
}

#[test]
fn data_that_codes_fewer_lines_than_rows_decodes_to_those_lines_only() {
    let dict = ccitt_dict(&[(b"K", int(0)), (b"Columns", int(8)), (b"Rows", int(100))]);
    let out = decode_within_10s(&TWO_G3_LINES, dict).unwrap();
    assert_eq!(out, HALF_BLACK.repeat(2));
}

#[test]
fn an_eol_in_a_line_ends_it_with_the_rest_white() {
    let data = [0x00, 0x1B, 0x00, 0x1B, 0x60];
    for end_of_line in [true, false] {
        let dict = ccitt_dict(&[
            (b"K", int(0)),
            (b"Columns", int(8)),
            (b"Rows", int(2)),
            (b"EndOfLine", PdfObject::Bool(end_of_line)),
        ]);
        let out = decode_within_10s(&data, dict).unwrap();
        assert_eq!(
            out,
            [[0xFF; 8], HALF_BLACK].concat(),
            "/EndOfLine {end_of_line}"
        );
    }
}

#[test]
fn eols_before_a_line_add_no_pixels_to_its_runs() {
    let data = bits(&(EOL.repeat(5) + WHITE_4_BLACK_4));
    let dict = ccitt_dict(&[(b"K", int(0)), (b"Columns", int(8))]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out, HALF_BLACK);
}

#[test]
fn an_rtc_after_the_last_line_adds_no_line() {
    let line = EOL.to_owned() + WHITE_4_BLACK_4;
    let data = bits(&(line.repeat(2) + &EOL.repeat(6)));
    for end_of_line in [true, false] {
        let dict = ccitt_dict(&[
            (b"K", int(0)),
            (b"Columns", int(8)),
            (b"EndOfLine", PdfObject::Bool(end_of_line)),
        ]);
        let out = decode_within_10s(&data, dict).unwrap();
        assert_eq!(out, HALF_BLACK.repeat(2), "/EndOfLine {end_of_line}");
    }
    let tagged = EOL.to_owned() + "1" + WHITE_4_BLACK_4;
    let data = bits(&(tagged.repeat(2) + &(EOL.to_owned() + "1").repeat(6)));
    let dict = ccitt_dict(&[(b"K", int(1)), (b"Columns", int(8))]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out, HALF_BLACK.repeat(2), "/K 1");
}

#[test]
fn an_eol_in_a_horizontal_code_ends_the_2d_line() {
    for first_run in ["1011", ""] {
        let data = bits(&("0".to_owned() + "001" + first_run + EOL + "1" + WHITE_4_BLACK_4));
        let dict = ccitt_dict(&[(b"K", int(1)), (b"Columns", int(8))]);
        let out = decode_within_10s(&data, dict).unwrap();
        assert_eq!(
            out,
            [[0xFF; 8], HALF_BLACK].concat(),
            "first run {first_run:?}"
        );
    }
}

fn decode_byte_aligned(data: &[u8], k: i64, columns: i64, rows: i64, end_of_line: bool) -> Vec<u8> {
    let dict = ccitt_dict(&[
        (b"K", int(k)),
        (b"Columns", int(columns)),
        (b"Rows", int(rows)),
        (b"EndOfLine", PdfObject::Bool(end_of_line)),
        (b"EncodedByteAlign", PdfObject::Bool(true)),
    ]);
    decode_within_10s(data, dict).unwrap()
}

#[test]
fn byte_aligned_group3_lines_are_aligned_before_any_eol_is_looked_for() {
    let decode = decode_byte_aligned;
    let white_29_black_3 = pixels(&("1".repeat(29) + "000"));
    let white_26_black_6 = pixels(&("1".repeat(26) + "000000"));
    assert_eq!(
        decode(&[0x02, 0x80, 0x02, 0x80], 0, 32, 2, false),
        white_29_black_3.repeat(2)
    );
    assert_eq!(
        decode(&[0x81, 0x40, 0x02, 0x80], 1, 32, 2, false),
        [white_29_black_3, white_26_black_6].concat()
    );
    assert_eq!(
        decode(&[0xB9, 0x00, 0x08], 1, 8, 2, false),
        [pixels("11000000"), pixels("11111111")].concat()
    );
    assert_eq!(
        decode(&[0x00, 0x01, 0xCC, 0x00, 0x01, 0xDB], 1, 8, 2, true),
        [[0xFF; 8], HALF_BLACK].concat()
    );
    assert_eq!(
        decode(&[0x00, 0x01, 0xDB, 0x00, 0x01, 0xDB], 1, 8, 2, true),
        HALF_BLACK.repeat(2)
    );
    let unfilled = bits(&(EOL.to_owned() + WHITE_4_BLACK_4).repeat(2));
    assert_eq!(decode(&unfilled, 0, 8, 2, true), HALF_BLACK.repeat(2));
}

#[test]
fn byte_aligned_group4_lines_are_aligned_only_where_end_of_line_is_false() {
    let decode =
        |code: String, end_of_line| decode_byte_aligned(&bits(&code), -1, 8, 2, end_of_line);
    let line = HORIZONTAL.to_owned() + WHITE_4_BLACK_4;
    assert_eq!(
        decode(line.clone() + "000000" + &line, false),
        HALF_BLACK.repeat(2),
        "no EOLs, the second line on a byte boundary"
    );
    assert_eq!(
        decode("0000".to_owned() + EOL + &line + "00" + EOL + &line, true),
        HALF_BLACK.repeat(2),
        "fill before each EOL, which ends on a byte boundary"
    );
    assert_eq!(
        decode(EOL.to_owned() + &line + "00" + EOL + &line, true),
        HALF_BLACK.repeat(2),
        "each EOL starting on a byte boundary"
    );
}

#[test]
fn eols_after_a_mixed_line_ended_by_an_eol_add_no_line() {
    let short_line = EOL.to_owned() + "1" + "1011";
    let tagged_eol = EOL.to_owned() + "1";
    let dict = ccitt_dict(&[(b"K", int(1)), (b"Columns", int(8))]);
    let rtc = decode_within_10s(&bits(&(short_line.clone() + &tagged_eol.repeat(6))), dict);
    assert_eq!(rtc.unwrap(), [0xFF; 8]);
    let data = bits(&(short_line + &tagged_eol.repeat(2) + WHITE_4_BLACK_4));
    let dict = ccitt_dict(&[(b"K", int(1)), (b"Columns", int(8)), (b"Rows", int(3))]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out, [[0xFF; 8], HALF_BLACK].concat());
}

#[test]
fn a_make_up_run_before_an_eol_is_painted() {
    let data = bits(&("1011".to_owned() + "0000001111" + EOL));
    let dict = ccitt_dict(&[(b"K", int(0)), (b"Columns", int(80)), (b"Rows", int(1))]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(
        out,
        pixels(&("1111".to_owned() + &"0".repeat(64) + &"1".repeat(12)))
    );
}

#[test]
fn fill_bits_before_an_eol_are_skipped() {
    let line = EOL.to_owned() + WHITE_4_BLACK_4;
    let data = bits(&("000".to_owned() + &line + "0000000" + &line));
    let dict = ccitt_dict(&[(b"K", int(0)), (b"Columns", int(8))]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out, HALF_BLACK.repeat(2));
}

#[test]
fn fill_bits_before_an_eol_inside_a_line_are_skipped() {
    let dict = ccitt_dict(&[(b"K", int(0)), (b"Columns", int(8)), (b"Rows", int(2))]);
    for fill in [3, 4, 7] {
        let data = bits(&("1011".to_owned() + &"0".repeat(fill) + EOL + WHITE_4_BLACK_4));
        let out = decode_within_10s(&data, dict.clone()).unwrap();
        assert_eq!(out, [[0xFF; 8], HALF_BLACK].concat(), "{fill} fill bits");
    }
    let data = bits(&(WHITE_2_BLACK_2.to_owned() + "00000" + EOL + WHITE_4_BLACK_4));
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out, [BLACK_2_AT_2, HALF_BLACK].concat());
}

#[test]
fn parameters_written_as_reals_decode_like_integers() {
    let real = PdfObject::Real;
    let line = HORIZONTAL.to_owned() + WHITE_4_BLACK_4;
    let data = bits(&line.repeat(3));
    let dict = ccitt_dict(&[
        (b"K", real(-1.0)),
        (b"Columns", real(8.0)),
        (b"Rows", real(2.0)),
    ]);
    assert_eq!(
        decode_within_10s(&data, dict).unwrap(),
        HALF_BLACK.repeat(2)
    );
}

#[test]
fn an_eol_in_place_of_a_2d_mode_code_ends_the_line_and_decoding_goes_on() {
    let short_line = HORIZONTAL.to_owned() + WHITE_2_BLACK_2;
    let line = HORIZONTAL.to_owned() + WHITE_4_BLACK_4;
    let group4 = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8))]);
    for fill in ["", "000"] {
        let data = bits(&(short_line.clone() + fill + EOL + &line));
        let out = decode_within_10s(&data, group4.clone()).unwrap();
        assert_eq!(out, [BLACK_2_AT_2, HALF_BLACK].concat(), "fill {fill:?}");
    }
    let at_a_black_a0 = bits(&("0000010".to_owned() + EOL + &line));
    let out = decode_within_10s(&at_a_black_a0, group4).unwrap();
    assert_eq!(out, [[0xFF; 8], HALF_BLACK].concat(), "a0 black");

    let tagged = "1".to_owned() + WHITE_4_BLACK_4 + "0" + &short_line + EOL + "0" + "111";
    let dict = ccitt_dict(&[(b"K", int(2)), (b"Columns", int(8))]);
    let out = decode_within_10s(&bits(&tagged), dict).unwrap();
    assert_eq!(
        out,
        [HALF_BLACK, BLACK_2_AT_2, BLACK_2_AT_2].concat(),
        "/K 2"
    );
}

#[test]
fn group3_decoding_stops_at_six_eols_counting_one_that_ended_a_line() {
    let decode = |code: String, k| {
        let dict = ccitt_dict(&[(b"K", int(k)), (b"Columns", int(8))]);
        decode_within_10s(&bits(&code), dict).unwrap()
    };
    let two_lines = HALF_BLACK.repeat(2);
    for (eol, k) in [(EOL.to_owned(), 0), (EOL.to_owned() + "1", 1)] {
        let tag = if k > 0 { "1" } else { "" };
        let line = tag.to_owned() + WHITE_4_BLACK_4;
        let short_line = tag.to_owned() + "1011";
        assert_eq!(
            decode(line.clone() + &eol.repeat(6) + WHITE_4_BLACK_4, k),
            HALF_BLACK,
            "/K {k}: a line, six EOLs"
        );
        assert_eq!(
            decode(line.clone() + &eol.repeat(5) + WHITE_4_BLACK_4, k),
            two_lines,
            "/K {k}: a line, five EOLs"
        );
        assert_eq!(
            decode(short_line.clone() + &eol.repeat(6) + WHITE_4_BLACK_4, k),
            [0xFF; 8],
            "/K {k}: a line ended by an EOL, five more"
        );
        assert_eq!(
            decode(short_line + &eol.repeat(5) + WHITE_4_BLACK_4, k),
            [[0xFF; 8], HALF_BLACK].concat(),
            "/K {k}: a line ended by an EOL, four more"
        );
    }
    let filled_rtc = ("0000".to_owned() + EOL).repeat(6);
    assert_eq!(
        decode(
            WHITE_4_BLACK_4.to_owned() + &filled_rtc + WHITE_4_BLACK_4,
            0
        ),
        HALF_BLACK,
        "six filled EOLs"
    );
}

#[test]
fn group4_decoding_stops_at_two_eols() {
    let line = HORIZONTAL.to_owned() + WHITE_4_BLACK_4;
    let short_line = HORIZONTAL.to_owned() + WHITE_2_BLACK_2;
    let decode = |code: String| {
        let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8))]);
        decode_within_10s(&bits(&code), dict).unwrap()
    };
    assert_eq!(decode(line.clone() + EOL + EOL + &line), HALF_BLACK, "EOFB");
    assert_eq!(
        decode(line.clone() + EOL + "000" + EOL + &line),
        HALF_BLACK,
        "filled EOFB"
    );
    assert_eq!(
        decode(line.clone() + EOL + &line),
        HALF_BLACK.repeat(2),
        "one EOL"
    );
    assert_eq!(
        decode(short_line + EOL + EOL + &line),
        BLACK_2_AT_2,
        "a line ended by an EOL, one more"
    );
}

#[test]
fn without_end_of_block_decoding_goes_on_past_eols_to_rows_or_the_end_of_the_data() {
    let decode = |code: String, k, rows| {
        let dict = ccitt_dict(&[
            (b"K", int(k)),
            (b"Columns", int(8)),
            (b"Rows", int(rows)),
            (b"EndOfBlock", PdfObject::Bool(false)),
        ]);
        decode_within_10s(&bits(&code), dict).unwrap()
    };
    let rtc = WHITE_4_BLACK_4.to_owned() + &EOL.repeat(6) + WHITE_4_BLACK_4;
    assert_eq!(decode(rtc.clone(), 0, 5), HALF_BLACK.repeat(2), "/K 0, RTC");
    assert_eq!(decode(rtc, 0, 1), HALF_BLACK, "/K 0, RTC, /Rows 1");
    let line = HORIZONTAL.to_owned() + WHITE_4_BLACK_4;
    let short_line = HORIZONTAL.to_owned() + WHITE_2_BLACK_2;
    assert_eq!(
        decode(line.clone() + EOL + EOL + &line, -1, 5),
        HALF_BLACK.repeat(2),
        "/K -1, EOFB"
    );
    assert_eq!(
        decode(short_line + EOL + EOL + &line, -1, 5),
        [BLACK_2_AT_2, HALF_BLACK].concat(),
        "/K -1, a line ended by an EOL, one more"
    );
}

#[test]
fn sixteen_bytes_decode_to_whole_lines_bounded_by_their_bits() {
    let dict = ccitt_dict(&[
        (b"K", int(-1)),
        (b"Columns", int(20_000)),
        (b"Rows", int(20_000)),
    ]);
    let out = decode_within_10s(&[0u8; 16], dict).unwrap();
    assert_eq!(out.len() % 20_000, 0, "{} bytes", out.len());
    assert!(out.len() / 20_000 <= 16 * 8, "{} lines", out.len() / 20_000);
}

#[test]
fn one_byte_with_huge_columns_and_no_rows_returns() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(10_000_000))]);
    let out = decode_within_10s(&[0xFF], dict).unwrap();
    assert_eq!(out.len() % 10_000_000, 0, "{} bytes", out.len());
    assert!(
        out.len() / 10_000_000 <= 8,
        "{} lines",
        out.len() / 10_000_000
    );
}

#[test]
fn group4_horizontal_mode_codes_the_pixels_it_names() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8)), (b"Rows", int(1))]);
    let out = decode_within_10s(&[0x26, 0xB4], dict.clone()).unwrap();
    assert_eq!(out, [0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    let unfinished = decode_within_10s(&[0x26, 0xB0], dict).unwrap();
    assert!(unfinished.is_empty(), "{unfinished:?}");
}

#[test]
fn a_pass_code_whose_b2_is_the_line_end_ends_the_line() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8))]);
    let out = decode_within_10s(&[0b0011_0110, 0b1100_0100], dict).unwrap();
    assert_eq!(out, [HALF_BLACK, [0xFF; 8]].concat());
}

#[test]
fn a_2d_code_that_cannot_be_decoded_ends_decoding_after_the_lines_before_it() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8))]);
    let first_line = [0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    let extension = [0b0010_0110, 0b1011_0100, 0b0000_1111];
    assert_eq!(
        decode_within_10s(&extension, dict.clone()).unwrap(),
        first_line
    );
    let left_of_a0 = [
        0b0010_0110,
        0b1011_0100,
        0b1111_0000,
        0b0110_1110,
        0b0000_1000,
    ];
    assert_eq!(decode_within_10s(&left_of_a0, dict).unwrap(), first_line);
}

#[test]
fn a_horizontal_run_past_the_line_is_cut_at_its_end() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(8))]);
    let out = decode_within_10s(&[0b0011_1111, 0b0000_0000], dict).unwrap();
    assert_eq!(out, [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
}

#[test]
fn each_v0_bit_on_a_white_reference_codes_one_white_line() {
    let dict = ccitt_dict(&[(b"K", int(-1)), (b"Columns", int(20_000))]);
    let out = decode_within_10s(&[0xFF; 16], dict).unwrap();
    assert_eq!(out.len(), 128 * 20_000, "{} lines", out.len() / 20_000);
    assert!(out.iter().all(|&b| b == 0xFF));
}

#[test]
fn black_is_1_swaps_the_bytes_of_decoded_lines() {
    let dict = ccitt_dict(&[
        (b"K", int(0)),
        (b"Columns", int(8)),
        (b"Rows", int(2)),
        (b"BlackIs1", PdfObject::Bool(true)),
    ]);
    let out = decode_within_10s(&TWO_G3_LINES, dict).unwrap();
    let line = [0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(out, [line, line].concat());
}

#[test]
fn group3_data_from_libtiff_decodes_every_code_of_both_colours() {
    const COLUMNS: usize = 5121;
    let data = fixture("ccitt_g3_every_code.bin");
    let lengths: Vec<usize> = (0..64).chain((64..=2560).step_by(64)).collect();
    for end_of_line in [true, false] {
        let dict = ccitt_dict(&[
            (b"K", int(0)),
            (b"Columns", int(COLUMNS as i64)),
            (b"Rows", int(lengths.len() as i64)),
            (b"EndOfLine", PdfObject::Bool(end_of_line)),
        ]);
        let out = decode_within_10s(&data, dict).unwrap();
        assert_eq!(
            out.len(),
            lengths.len() * COLUMNS,
            "/EndOfLine {end_of_line}: {} bytes",
            out.len()
        );
        let wrong: Vec<usize> = lengths
            .iter()
            .zip(out.chunks(COLUMNS))
            .filter(|&(&v, row)| {
                let mut expected = [0xFF; COLUMNS];
                expected[v..2 * v].fill(0x00);
                row != expected
            })
            .map(|(&v, _)| v)
            .collect();
        assert!(
            wrong.is_empty(),
            "/EndOfLine {end_of_line}: rows of these run lengths differ: {wrong:?}"
        );
    }
}

const EVERY_MODE_COLUMNS: usize = 200;
const EVERY_MODE_BLACK: [&[(usize, usize)]; 15] = [
    &[(10, 20), (30, 40), (100, 180)],
    &[(10, 20), (30, 40), (100, 180)],
    &[(11, 21), (32, 42), (103, 183)],
    &[(10, 20), (30, 40), (100, 180)],
    &[(30, 40), (100, 180)],
    &[(0, 5), (30, 40), (150, 200)],
    &[],
    &[(0, 200)],
    &[
        (50, 51),
        (52, 53),
        (54, 55),
        (56, 57),
        (58, 59),
        (60, 61),
        (62, 63),
        (64, 65),
        (66, 67),
        (68, 69),
        (199, 200),
    ],
    &[(1, 2)],
    &[(20, 50), (60, 120)],
    &[(20, 120)],
    &[(20, 150), (170, 180)],
    &[(50, 60), (100, 110)],
    &[(5, 50), (100, 110)],
];

fn every_mode_rows_differing(name: &str, parms: &[(&[u8], PdfObject)]) -> Vec<usize> {
    let data = fixture(name);
    let out = decode_within_10s(&data, ccitt_dict(parms)).unwrap();
    assert_eq!(
        out.len(),
        EVERY_MODE_BLACK.len() * EVERY_MODE_COLUMNS,
        "{} bytes",
        out.len()
    );
    EVERY_MODE_BLACK
        .iter()
        .zip(out.chunks(EVERY_MODE_COLUMNS))
        .enumerate()
        .filter(|(_, (black, row))| {
            let mut expected = [0xFF; EVERY_MODE_COLUMNS];
            for &(start, end) in black.iter() {
                expected[start..end].fill(0x00);
            }
            row[..] != expected
        })
        .map(|(y, _)| y)
        .collect()
}

#[test]
fn group4_data_from_libtiff_decodes_every_mode() {
    let wrong = every_mode_rows_differing(
        "ccitt_g4_every_mode.bin",
        &[
            (b"K", int(-1)),
            (b"Columns", int(EVERY_MODE_COLUMNS as i64)),
        ],
    );
    assert!(wrong.is_empty(), "rows differ: {wrong:?}");
}

#[test]
fn mixed_group3_data_from_libtiff_decodes_its_2d_lines() {
    for end_of_line in [true, false] {
        let wrong = every_mode_rows_differing(
            "ccitt_g3_2d.bin",
            &[
                (b"K", int(2)),
                (b"Columns", int(EVERY_MODE_COLUMNS as i64)),
                (b"Rows", int(EVERY_MODE_BLACK.len() as i64)),
                (b"EndOfLine", PdfObject::Bool(end_of_line)),
            ],
        );
        assert!(
            wrong.is_empty(),
            "/EndOfLine {end_of_line}: rows differ: {wrong:?}"
        );
    }
}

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
    let line = [0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00];
    assert_eq!(out, [line, line].concat());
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
    let half_black = [0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00];
    assert_eq!(out, [half_black, [0xFF; 8]].concat());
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
    let dict = ccitt_dict(&[
        (b"K", int(0)),
        (b"Columns", int(COLUMNS as i64)),
        (b"Rows", int(lengths.len() as i64)),
        (b"EndOfLine", PdfObject::Bool(true)),
    ]);
    let out = decode_within_10s(&data, dict).unwrap();
    assert_eq!(out.len(), lengths.len() * COLUMNS, "{} bytes", out.len());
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
        "rows of these run lengths differ: {wrong:?}"
    );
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
    let wrong = every_mode_rows_differing(
        "ccitt_g3_2d.bin",
        &[
            (b"K", int(2)),
            (b"Columns", int(EVERY_MODE_COLUMNS as i64)),
            (b"Rows", int(EVERY_MODE_BLACK.len() as i64)),
            (b"EndOfLine", PdfObject::Bool(true)),
        ],
    );
    assert!(wrong.is_empty(), "rows differ: {wrong:?}");
}

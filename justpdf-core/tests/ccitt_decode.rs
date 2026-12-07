#[path = "common/ccitt.rs"]
mod ccitt;
#[path = "common/timeout.rs"]
mod timeout;

use ccitt::TWO_G3_LINES;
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
fn a_line_that_consumes_no_bits_stops_decoding() {
    let dict = ccitt_dict(&[
        (b"K", int(-1)),
        (b"Columns", int(8)),
        (b"EndOfBlock", PdfObject::Bool(false)),
    ]);
    let out = decode_within_10s(&[0u8; 4], dict).unwrap();
    assert_eq!(
        out,
        [0xFF; 8],
        "{} lines: expected the one line read without a bit, then a stop; \
         once #246 is fixed this data holds no such line",
        out.len() / 8
    );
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
    let data = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/ccitt_g3_every_code.bin"),
    )
    .unwrap();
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

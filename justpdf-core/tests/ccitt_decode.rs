use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::stream::decode_stream;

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
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(decode_stream(&data, &dict));
    });
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("decode_stream panicked or did not finish within 10 s")
}

/// Two Group 3 1D lines of 8 pixels, each 4 white (`1011`) then 4 black
/// (`011`), ITU-T T.4 Table 2: `1011011 1011011 00`.
const TWO_G3_LINES: [u8; 2] = [0b1011_0111, 0b0110_1100];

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

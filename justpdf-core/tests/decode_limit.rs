#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/stream.rs"]
mod stream;

use justpdf_core::image::{decode_image, rgba_len};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::stream::{decode_stream, decode_stream_cow, decode_stream_tolerant};
use justpdf_core::{JustPdfError, PdfDocument};
use stream::{MIB, empty_doc, filtered, image, zlib_of};

const FLOOR: usize = 100 * MIB;

fn hex_padded(data: &[u8], len: usize) -> Vec<u8> {
    let mut out: Vec<u8> = data
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .collect();
    assert!(out.len() < len);
    out.resize(len - 1, b' ');
    out.push(b'>');
    out
}

#[track_caller]
fn assert_refused(result: justpdf_core::Result<Vec<u8>>, filter: &str, limit: usize) {
    match result {
        Err(JustPdfError::DecodeLimitExceeded {
            filter: f,
            limit: l,
        }) => {
            assert_eq!((f.as_str(), l), (filter, limit));
        }
        Err(e) => panic!("expected DecodeLimitExceeded({filter}, {limit}), got {e}"),
        Ok(out) => panic!(
            "expected DecodeLimitExceeded({filter}, {limit}), decoded {} bytes",
            out.len()
        ),
    }
}

#[test]
fn flate_64_mib_from_about_63_kb_decodes() {
    let data = zlib_of(&[0], 64 * MIB);
    assert!(data.len() < 70_000, "{} bytes", data.len());
    let out = decode_stream(&data, &filtered(&["FlateDecode"])).unwrap();
    assert_eq!(out.len(), 64 * MIB);
}

#[test]
fn flate_decodes_to_the_floor_and_not_a_byte_past_it() {
    let dict = filtered(&["FlateDecode"]);
    let at = zlib_of(&[0], FLOOR);
    assert!(200 * at.len() < FLOOR, "{} bytes", at.len());
    assert_eq!(decode_stream(&at, &dict).unwrap().len(), FLOOR);

    let past = zlib_of(&[0], FLOOR + 1);
    assert_refused(decode_stream(&past, &dict), "FlateDecode", FLOOR);
}

#[test]
fn the_limit_is_200_times_the_encoded_length_above_the_floor() {
    let encoded_len = 700_000;
    let limit = 200 * encoded_len;
    assert!(limit > FLOOR);
    let dict = filtered(&["ASCIIHexDecode", "FlateDecode"]);

    let at = hex_padded(&zlib_of(&[0], limit), encoded_len);
    assert_eq!(decode_stream(&at, &dict).unwrap().len(), limit);

    let past = hex_padded(&zlib_of(&[0], limit + 1), encoded_len);
    assert_refused(decode_stream(&past, &dict), "FlateDecode", limit);
}

#[test]
fn every_stage_of_a_chain_is_limited_not_only_the_last() {
    let hex_digits = 120 * MIB;
    assert!(hex_digits > FLOOR && hex_digits / 2 < FLOOR);
    let data = zlib_of(b"0", hex_digits);
    let dict = filtered(&["FlateDecode", "ASCIIHexDecode"]);
    assert_refused(decode_stream(&data, &dict), "FlateDecode", FLOOR);
}

#[test]
fn run_length_after_flate_is_limited() {
    let pair_bytes = 2 * MIB;
    assert!(pair_bytes / 2 * 128 > FLOOR);
    let data = zlib_of(&[129, 0], pair_bytes);
    let dict = filtered(&["FlateDecode", "RunLengthDecode"]);
    assert_refused(decode_stream(&data, &dict), "RunLengthDecode", FLOOR);
}

#[test]
fn ascii85_after_flate_is_limited() {
    let zs = 30 * MIB;
    assert!(zs * 4 > FLOOR);
    let data = zlib_of(b"z", zs);
    let dict = filtered(&["FlateDecode", "ASCII85Decode"]);
    assert_refused(decode_stream(&data, &dict), "ASCII85Decode", FLOOR);
}

struct BitWriter {
    bytes: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bits: 0,
        }
    }

    fn put(&mut self, value: u32, width: u32) {
        for i in (0..width).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 == 1 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }
}

fn lzw_zeros(repeats: usize) -> (Vec<u8>, usize) {
    let mut w = BitWriter::new();
    let mut width = 9;
    let mut table = 258usize;
    let mut decoded = 1;
    w.put(0, width);
    for code in 258..4096u32 {
        w.put(code, width);
        decoded += code as usize - 256;
        table += 1;
        if table + 1 >= 1 << width && width < 12 {
            width += 1;
        }
    }
    for _ in 0..repeats {
        w.put(4095, width);
        decoded += 3839;
    }
    w.put(257, width);
    (w.bytes, decoded)
}

#[test]
fn lzw_is_limited() {
    let dict = filtered(&["LZWDecode"]);
    let (small, small_len) = lzw_zeros(10);
    assert_eq!(decode_stream(&small, &dict).unwrap(), vec![0; small_len]);

    let (bomb, bomb_len) = lzw_zeros(30_000);
    assert!(bomb_len > FLOOR && 200 * bomb.len() < FLOOR);
    assert_refused(decode_stream(&bomb, &dict), "LZWDecode", FLOOR);
}

fn ccitt(parms: &[(&[u8], i64)]) -> PdfDict {
    let mut p = PdfDict::new();
    for (key, value) in parms {
        p.insert(key.to_vec(), PdfObject::Integer(*value));
    }
    let mut d = filtered(&["CCITTFaxDecode"]);
    d.insert(b"DecodeParms".to_vec(), PdfObject::Dict(p));
    d
}

fn white_lines_640(lines: usize) -> Vec<u8> {
    let mut w = BitWriter::new();
    for _ in 0..lines {
        w.put(0b0110_0111, 8);
        w.put(0b0011_0101, 8);
    }
    w.bytes
}

#[test]
fn ccitt_lines_are_limited() {
    let dict = ccitt(&[(b"K", 0), (b"Columns", 640), (b"Rows", 200_000)]);
    let small = white_lines_640(3);
    assert_eq!(decode_stream(&small, &dict).unwrap(), vec![0xFF; 3 * 640]);

    let bomb = white_lines_640(200_000);
    assert!(200_000 * 640 > FLOOR && 200 * bomb.len() < FLOOR);
    assert_refused(decode_stream(&bomb, &dict), "CCITTFaxDecode", FLOOR);
}

#[test]
fn ccitt_columns_wider_than_the_limit_are_refused() {
    let dict = ccitt(&[(b"K", -1), (b"Columns", 200_000_000)]);
    assert_refused(decode_stream(&[0xFF], &dict), "CCITTFaxDecode", FLOOR);
}

#[test]
fn tolerant_and_cow_decoding_apply_the_limit() {
    let data = zlib_of(&[0], FLOOR + 1);
    let dict = filtered(&["FlateDecode"]);
    assert_refused(decode_stream_tolerant(&data, &dict), "FlateDecode", FLOOR);
    assert_refused(
        decode_stream_cow(&data, &dict).map(|c| c.into_owned()),
        "FlateDecode",
        FLOOR,
    );
}

#[test]
fn tolerant_decoding_still_recovers_a_broken_stream_under_the_limit() {
    let mut data = zlib_of(&[7], 4 * MIB);
    *data.last_mut().unwrap() ^= 0xFF;
    let dict = filtered(&["FlateDecode"]);
    assert!(matches!(
        decode_stream(&data, &dict),
        Err(JustPdfError::StreamDecode { .. })
    ));
    let out = decode_stream_tolerant(&data, &dict).unwrap();
    assert!(out.len() > 2 * MIB, "{} bytes", out.len());
    assert!(out.iter().all(|&b| b == 7));
}

#[test]
fn tolerant_decoding_does_not_skip_a_filter_past_the_limit() {
    let mut data = zlib_of(&[129, 0], 2 * MIB);
    *data.last_mut().unwrap() ^= 0xFF;
    let dict = filtered(&["FlateDecode", "RunLengthDecode"]);
    assert!(matches!(
        decode_stream(&data, &dict),
        Err(JustPdfError::StreamDecode { .. })
    ));
    assert_refused(
        decode_stream_tolerant(&data, &dict),
        "RunLengthDecode",
        FLOOR,
    );
}

const RGB_W: i64 = 4000;
const RGB_H: i64 = 10_000;
const RGB_LEN: usize = 4000 * 10_000 * 3;
const _: () = assert!(RGB_LEN > FLOOR);

#[test]
fn an_image_larger_than_the_floor_decodes_to_its_size() {
    let data = zlib_of(&[0], RGB_LEN);
    assert!(200 * data.len() < FLOOR);
    let dict = image(RGB_W, RGB_H, b"DeviceRGB", 8, &["FlateDecode"]);
    let img = decode_image(&data, &dict, &empty_doc()).unwrap();
    assert_eq!(img.data.len(), RGB_LEN);
}

#[test]
fn image_data_past_the_image_size_is_refused() {
    let data = zlib_of(&[0], RGB_LEN + 1);
    let dict = image(RGB_W, RGB_H, b"DeviceRGB", 8, &["FlateDecode"]);
    assert_refused(
        decode_image(&data, &dict, &empty_doc()).map(|img| img.data),
        "FlateDecode",
        RGB_LEN,
    );
}

#[test]
fn a_colour_space_named_by_reference_limits_as_the_name_does() {
    let doc = PdfDocument::from_bytes(pdf::pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>"),
        (2, "<< /Type /Pages /Kids [] /Count 0 >>"),
        (3, "/DeviceRGB"),
    ]))
    .unwrap();
    let data = zlib_of(&[0], RGB_LEN + 1);
    let mut dict = image(RGB_W, RGB_H, b"DeviceRGB", 8, &["FlateDecode"]);
    let name = IndirectRef {
        obj_num: 3,
        gen_num: 0,
    };
    dict.insert(b"ColorSpace".to_vec(), PdfObject::Reference(name));
    assert_refused(
        decode_image(&data, &dict, &doc).map(|img| img.data),
        "FlateDecode",
        RGB_LEN,
    );
}

#[test]
fn a_ccitt_image_is_limited_by_one_byte_a_pixel() {
    let lines = 200_000;
    assert!(640 * lines as usize / 8 < FLOOR && 640 * lines as usize > FLOOR);
    let mut dict = image(640, lines, b"DeviceGray", 1, &["CCITTFaxDecode"]);
    let mut parms = PdfDict::new();
    parms.insert(b"K".to_vec(), PdfObject::Integer(0));
    parms.insert(b"Columns".to_vec(), PdfObject::Integer(640));
    parms.insert(b"Rows".to_vec(), PdfObject::Integer(lines));
    dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));
    let data = white_lines_640(lines as usize);
    let img = decode_image(&data, &dict, &empty_doc()).unwrap();
    assert_eq!(img.data.len(), 640 * lines as usize);
}

#[test]
fn an_image_dictionary_does_not_raise_decode_streams_limit() {
    let data = zlib_of(&[0], RGB_LEN);
    let dict = image(RGB_W, RGB_H, b"DeviceRGB", 8, &["FlateDecode"]);
    assert_refused(decode_stream(&data, &dict), "FlateDecode", FLOOR);
}

#[test]
fn an_image_size_decode_image_refuses_does_not_raise_the_limit() {
    assert!(rgba_len(100_000, 100_000).is_none());
    let data = zlib_of(&[0], FLOOR + 1);
    let dict = image(
        100_000,
        100_000,
        b"DeviceRGB",
        8,
        &["FlateDecode", "DCTDecode"],
    );
    assert_refused(
        decode_image(&data, &dict, &empty_doc()).map(|img| img.data),
        "FlateDecode",
        FLOOR,
    );
}

fn png_predicted_rgb(rows: usize, extra: usize) -> (Vec<u8>, PdfDict) {
    let row: Vec<u8> = std::iter::once(2)
        .chain(std::iter::repeat_n(0, RGB_W as usize * 3))
        .collect();
    let data = zlib_of(&row, row.len() * rows + extra);
    let mut parms = PdfDict::new();
    for (key, value) in [
        (&b"Predictor"[..], 10),
        (b"Colors", 3),
        (b"BitsPerComponent", 8),
        (b"Columns", RGB_W),
    ] {
        parms.insert(key.to_vec(), PdfObject::Integer(value));
    }
    let mut dict = image(RGB_W, RGB_H, b"DeviceRGB", 8, &["FlateDecode"]);
    dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));
    (data, dict)
}

#[test]
fn a_png_predicted_image_larger_than_the_floor_decodes() {
    let (data, dict) = png_predicted_rgb(RGB_H as usize, 0);
    let img = decode_image(&data, &dict, &empty_doc()).unwrap();
    assert_eq!(img.data, vec![0; RGB_LEN]);
}

#[test]
fn png_predicted_data_past_the_image_size_is_refused() {
    let (data, dict) = png_predicted_rgb(RGB_H as usize, 1);
    assert_refused(
        decode_image(&data, &dict, &empty_doc()).map(|img| img.data),
        "FlateDecode",
        RGB_LEN,
    );
}

fn hex_lines_of_zeros(digits: usize) -> Vec<u8> {
    let line = [
        &[b'0'; 64][..],
        b"
",
    ]
    .concat();
    let lines = digits / 64;
    let mut hex = line.repeat(lines);
    hex.resize(hex.len() + digits % 64, b'0');
    hex.push(b'>');
    hex
}

#[test]
fn a_hex_after_flate_image_larger_than_the_floor_decodes() {
    let hex = hex_lines_of_zeros(2 * RGB_LEN);
    assert!(hex.len() > 2 * RGB_LEN && hex.len() < 3 * RGB_LEN);
    let data = zlib_of(&hex, hex.len());
    let dict = image(
        RGB_W,
        RGB_H,
        b"DeviceRGB",
        8,
        &["FlateDecode", "ASCIIHexDecode"],
    );
    let img = decode_image(&data, &dict, &empty_doc()).unwrap();
    assert_eq!(img.data, vec![0; RGB_LEN]);
}

#[test]
fn a_stage_before_another_decoder_is_limited_to_three_times_the_image_size() {
    let data = zlib_of(b"00  ", 3 * RGB_LEN + 4);
    let dict = image(
        RGB_W,
        RGB_H,
        b"DeviceRGB",
        8,
        &["FlateDecode", "ASCIIHexDecode"],
    );
    assert_refused(
        decode_image(&data, &dict, &empty_doc()).map(|img| img.data),
        "FlateDecode",
        3 * RGB_LEN,
    );
}

#[test]
fn the_last_stage_of_an_image_chain_is_limited_to_the_image_size() {
    let pairs = RGB_LEN / 128 + 1;
    let data = zlib_of(&[129, 0], 2 * pairs);
    let dict = image(
        RGB_W,
        RGB_H,
        b"DeviceRGB",
        8,
        &["FlateDecode", "RunLengthDecode"],
    );
    assert_refused(
        decode_image(&data, &dict, &empty_doc()).map(|img| img.data),
        "RunLengthDecode",
        RGB_LEN,
    );
}

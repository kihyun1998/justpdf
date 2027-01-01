//! `image::decode_image` applies a stream's whole filter chain and reads `/JBIG2Globals`.

#[path = "common/ccitt.rs"]
mod ccitt;
#[path = "common/encode.rs"]
mod encode;
#[path = "common/timeout.rs"]
mod timeout;

use ccitt::TWO_G3_LINES;
use encode::{flate, red_8x8_jpeg, stream_obj};
use timeout::within_10s;

use std::io::Write;

use justpdf_core::PdfDocument;
use justpdf_core::error::JustPdfError;
use justpdf_core::image::decode_image;
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};

/// A PDF file holding `objs` as objects 1, 2, … (object 1 the catalog).
fn pdf_file(objs: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        writeln!(out, "{} 0 obj", i + 1).unwrap();
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    write!(out, "xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).unwrap();
    for off in offsets {
        writeln!(out, "{off:010} 00000 n ").unwrap();
    }
    write!(
        out,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objs.len() + 1
    )
    .unwrap();
    out
}

/// A one-page document whose object 4 is `globals_obj` (when given).
fn doc_with(globals_obj: Option<&[u8]>) -> PdfDocument {
    let mut objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 10 10] >>".to_vec(),
    ];
    objs.extend(globals_obj.map(<[u8]>::to_vec));
    PdfDocument::from_bytes(pdf_file(&objs)).unwrap()
}

fn name(n: &[u8]) -> PdfObject {
    PdfObject::Name(n.to_vec())
}

fn image_dict(w: i64, h: i64, cs: &[u8], filter: PdfObject) -> PdfDict {
    let mut d = PdfDict::new();
    d.insert(b"Type".to_vec(), name(b"XObject"));
    d.insert(b"Subtype".to_vec(), name(b"Image"));
    d.insert(b"Width".to_vec(), PdfObject::Integer(w));
    d.insert(b"Height".to_vec(), PdfObject::Integer(h));
    d.insert(b"ColorSpace".to_vec(), name(cs));
    d.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(8));
    d.insert(b"Filter".to_vec(), filter);
    d
}

#[test]
fn a_flate_wrapped_jpeg_decodes_like_the_bare_jpeg() {
    let doc = doc_with(None);
    let jpeg = red_8x8_jpeg();
    let bare = decode_image(
        &jpeg,
        &image_dict(8, 8, b"DeviceRGB", name(b"DCTDecode")),
        &doc,
    )
    .unwrap();
    let chain = PdfObject::Array(vec![name(b"FlateDecode"), name(b"DCTDecode")]);
    let wrapped =
        decode_image(&flate(&jpeg), &image_dict(8, 8, b"DeviceRGB", chain), &doc).unwrap();
    assert_eq!(
        (wrapped.width, wrapped.height, wrapped.components),
        (8, 8, 3)
    );
    assert_eq!(wrapped.data, bare.data);
}

#[test]
fn a_raw_image_behind_two_filters_decodes() {
    let doc = doc_with(None);
    let pixels: Vec<u8> = (0..4u8).flat_map(|i| [i * 60, 255 - i * 60, 7]).collect();
    let hex: Vec<u8> = flate(&pixels)
        .iter()
        .flat_map(|b| format!("{b:02X}").into_bytes())
        .chain(*b">")
        .collect();
    let chain = PdfObject::Array(vec![name(b"ASCIIHexDecode"), name(b"FlateDecode")]);
    let img = decode_image(&hex, &image_dict(2, 2, b"DeviceRGB", chain), &doc).unwrap();
    assert_eq!(img.data, pixels);
}

/// An embedded JBIG2 stream for a blank 8×8 page: page information, end of page.
fn blank_jbig2_page() -> Vec<u8> {
    [jbig2_page_info(8, 8), jbig2_segment(1, 49, &[])].concat()
}

fn jbig2_dict(globals: Option<u32>) -> PdfDict {
    let mut d = image_dict(8, 8, b"DeviceGray", name(b"JBIG2Decode"));
    d.insert(b"BitsPerComponent".to_vec(), PdfObject::Integer(1));
    if let Some(n) = globals {
        let mut parms = PdfDict::new();
        parms.insert(
            b"JBIG2Globals".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: n,
                gen_num: 0,
            }),
        );
        d.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));
    }
    d
}

#[test]
fn a_jbig2_page_without_globals_decodes() {
    let doc = doc_with(None);
    let img = decode_image(&blank_jbig2_page(), &jbig2_dict(None), &doc).unwrap();
    assert_eq!((img.width, img.height), (8, 8));
    assert!(img.data.iter().all(|&p| p == 0xFF));
}

/// An embedded JBIG2 segment on page 1.
fn jbig2_segment(number: u32, seg_type: u8, data: &[u8]) -> Vec<u8> {
    let mut b = number.to_be_bytes().to_vec();
    b.extend_from_slice(&[seg_type, 0x00, 1]);
    b.extend_from_slice(&(data.len() as u32).to_be_bytes());
    b.extend_from_slice(data);
    b
}

fn jbig2_page_info(width: u32, height: u32) -> Vec<u8> {
    let mut data = [width.to_be_bytes(), height.to_be_bytes()].concat();
    data.extend_from_slice(&[0; 11]);
    jbig2_segment(0, 48, &data)
}

/// The width and height of a 1-bit bitmap of 2,500,000,000 bytes: more than
/// `i32::MAX`, fewer than `u32::MAX`.
const PAST_THE_LIMIT: (u32, u32) = (200_000, 100_000);

fn assert_refused_by_the_jbig2_limit(data: Vec<u8>, globals: Option<Vec<u8>>) {
    let err = within_10s("decoding an oversized JBIG2 image", move || {
        let doc = doc_with(globals.as_deref());
        let dict = jbig2_dict(globals.is_some().then_some(4));
        decode_image(&data, &dict, &doc).unwrap_err()
    });
    match err {
        JustPdfError::StreamDecode { filter, detail } => {
            assert_eq!(filter, "JBIG2Decode");
            assert!(detail.contains("allocation limit exceeded"), "{detail}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_jbig2_page_past_the_limit_is_refused_before_it_allocates() {
    let (width, height) = PAST_THE_LIMIT;
    assert_refused_by_the_jbig2_limit(jbig2_page_info(width, height), None);
}

#[test]
fn a_jbig2_page_with_globals_past_the_limit_is_refused_before_it_allocates() {
    let (width, height) = PAST_THE_LIMIT;
    let globals = stream_obj("", &[]);
    assert_refused_by_the_jbig2_limit(jbig2_page_info(width, height), Some(globals));
}

#[test]
fn a_jbig2_region_past_the_limit_is_refused_before_it_allocates() {
    let (width, height) = PAST_THE_LIMIT;
    let template_0_at_pixels = [3, 0xFF, 0xFD, 0xFF, 2, 0xFE, 0xFE, 0xFE];
    let mut region = [width.to_be_bytes(), height.to_be_bytes()].concat();
    region.extend_from_slice(&[0; 10]);
    region.extend_from_slice(&template_0_at_pixels);
    region.extend_from_slice(&[0; 8]);
    let data = [jbig2_page_info(8, 8), jbig2_segment(1, 38, &region)].concat();
    assert_refused_by_the_jbig2_limit(data, None);
}

#[test]
fn jbig2_globals_that_do_not_resolve_are_an_error() {
    let doc = doc_with(None);
    assert!(decode_image(&blank_jbig2_page(), &jbig2_dict(Some(9)), &doc).is_err());
}

#[test]
fn jbig2_globals_that_are_not_a_stream_are_an_error() {
    let doc = doc_with(Some(b"<< /Type /Foo >>"));
    assert!(decode_image(&blank_jbig2_page(), &jbig2_dict(Some(4)), &doc).is_err());
}

#[test]
fn a_flate_compressed_globals_stream_is_read() {
    let doc = doc_with(Some(&stream_obj("/Filter /FlateDecode", &flate(&[]))));
    let img = decode_image(&blank_jbig2_page(), &jbig2_dict(Some(4)), &doc).unwrap();
    assert_eq!((img.width, img.height), (8, 8));
}

#[test]
fn jbig2_globals_are_read_through_referenced_parms_and_a_referenced_filter() {
    let (width, height) = PAST_THE_LIMIT;
    let doc = PdfDocument::from_bytes(pdf_file(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
        b"/FlateDecode".to_vec(),
        stream_obj("/Filter 3 0 R", &flate(&jbig2_page_info(width, height))),
        b"<< /JBIG2Globals 4 0 R >>".to_vec(),
    ]))
    .unwrap();
    let mut dict = jbig2_dict(None);
    let parms = IndirectRef {
        obj_num: 5,
        gen_num: 0,
    };
    dict.insert(b"DecodeParms".to_vec(), PdfObject::Reference(parms));
    match decode_image(&blank_jbig2_page(), &dict, &doc) {
        Err(JustPdfError::StreamDecode { detail, .. }) => {
            assert!(detail.contains("allocation limit exceeded"), "{detail}");
        }
        other => panic!("the globals' oversized page was not read: {other:?}"),
    }
}

#[test]
fn jbig2_globals_are_read_from_the_codec_filters_parms() {
    let doc = doc_with(None);
    let mut d = jbig2_dict(Some(9));
    let parms = d.get(b"DecodeParms").unwrap().clone();
    d.insert(
        b"Filter".to_vec(),
        PdfObject::Array(vec![name(b"FlateDecode"), name(b"JBIG2Decode")]),
    );
    d.insert(
        b"DecodeParms".to_vec(),
        PdfObject::Array(vec![PdfObject::Null, parms]),
    );
    assert!(decode_image(&flate(&blank_jbig2_page()), &d, &doc).is_err());

    // The same globals under the Flate filter's slot do not apply to JBIG2.
    let mut d = jbig2_dict(Some(9));
    let parms = d.get(b"DecodeParms").unwrap().clone();
    d.insert(
        b"Filter".to_vec(),
        PdfObject::Array(vec![name(b"FlateDecode"), name(b"JBIG2Decode")]),
    );
    d.insert(
        b"DecodeParms".to_vec(),
        PdfObject::Array(vec![parms, PdfObject::Null]),
    );
    assert!(decode_image(&flate(&blank_jbig2_page()), &d, &doc).is_ok());
}

/// A one-page PDF drawing the image XObject `Im0` over the page.
fn pdf_with_image(image_dict: &str, image_data: &[u8]) -> Vec<u8> {
    pdf_file(&[
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>".to_vec(),
        stream_obj("", b"q 100 0 0 100 0 0 cm /Im0 Do Q"),
        stream_obj(image_dict, image_data),
    ])
}

/// A `size`×`size` JPEG of noise (large enough not to be skipped as small).
fn noise_jpeg(size: u32) -> Vec<u8> {
    let mut x: u32 = 1;
    let rgb: Vec<u8> = (0..size * size * 3)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as u8
        })
        .collect();
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 95)
        .encode(&rgb, size, size, image::ExtendedColorType::Rgb8)
        .unwrap();
    buf.into_inner()
}

#[test]
fn compression_recompresses_a_flate_wrapped_jpeg() {
    use justpdf_core::writer::{CompressOptions, compress_pdf};
    let jpeg = noise_jpeg(200);
    let dict = "/Type /XObject /Subtype /Image /Width 200 /Height 200 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter [/FlateDecode /DCTDecode]";
    let pdf = pdf_with_image(dict, &flate(&jpeg));
    let mut options = CompressOptions::preset_high();
    options.max_image_dpi = None;
    let (_, stats) = compress_pdf(&pdf, &options).unwrap();
    assert_eq!(stats.images_found, 1);
    assert_eq!(stats.images_skipped, 0, "{stats:?}");
}

#[test]
fn the_jpeg_bytes_of_a_flate_wrapped_jpeg_are_the_jpeg() {
    use justpdf_core::image::extract_jpeg_bytes;
    let jpeg = red_8x8_jpeg();
    let chain = PdfObject::Array(vec![name(b"FlateDecode"), name(b"DCTDecode")]);
    let dict = image_dict(8, 8, b"DeviceRGB", chain);
    assert_eq!(extract_jpeg_bytes(&flate(&jpeg), &dict).unwrap(), jpeg);
    let bare = image_dict(8, 8, b"DeviceRGB", name(b"DCTDecode"));
    assert_eq!(extract_jpeg_bytes(&jpeg, &bare).unwrap(), jpeg);
}

/// `decode_image` of `data` under `dict` on another thread: fails after 10 s,
/// or at once if decoding panics, instead of hanging the run.
fn decode_within_10s(
    data: &[u8],
    dict: PdfDict,
) -> justpdf_core::Result<justpdf_core::image::DecodedImage> {
    let data = data.to_vec();
    within_10s("decode_image", move || {
        decode_image(&data, &dict, &doc_with(None))
    })
}

#[test]
fn an_image_of_no_or_overflowing_size_is_refused() {
    for (w, h) in [
        (40_000, 40_000),
        (70_000, 70_000),
        (0, 10),
        (10, 0),
        (-1, 10),
    ] {
        let dict = image_dict(w, h, b"DeviceRGB", name(b"ASCIIHexDecode"));
        assert!(decode_within_10s(b"00>", dict).is_err(), "{w} x {h}");
    }
    // CCITT, its stream kept small by /DecodeParms.
    let mut dict = image_dict(70_000, 70_000, b"DeviceGray", name(b"CCITTFaxDecode"));
    let mut parms = PdfDict::new();
    parms.insert(b"Columns".to_vec(), PdfObject::Integer(8));
    parms.insert(b"Rows".to_vec(), PdfObject::Integer(1));
    dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));
    assert!(
        decode_within_10s(&[0x00], dict).is_err(),
        "CCITT 70000 x 70000"
    );
}

#[test]
fn a_jpeg_takes_its_size_from_the_codec_not_a_bad_dictionary_size() {
    let dict = image_dict(0, 0, b"DeviceRGB", name(b"DCTDecode"));
    let decoded = decode_within_10s(&red_8x8_jpeg(), dict).unwrap();
    assert_eq!((decoded.width, decoded.height), (8, 8));
}

fn flat_cmyk_jpeg(samples: [u8; 4], adobe_transform: Option<u8>) -> Vec<u8> {
    let segment = |marker: u8, body: &[u8]| {
        let length = (body.len() as u16 + 2).to_be_bytes();
        [&[0xFF, marker][..], &length, body].concat()
    };
    let one_code = |class: u8, symbol: u8| {
        let mut table = vec![class << 4, 1];
        table.resize(17, 0);
        table.push(symbol);
        segment(0xC4, &table)
    };
    let components = |tail: &[u8]| -> Vec<u8> {
        (1..=4)
            .flat_map(|id| [&[id][..], tail].concat())
            .collect::<Vec<u8>>()
    };
    let mut bits = String::new();
    for sample in samples {
        let dc = i32::from(sample) - 128;
        assert!((64..128).contains(&dc.abs()));
        let code = if dc < 0 { dc + 127 } else { dc };
        bits += &format!("0{code:07b}0");
    }
    while !bits.len().is_multiple_of(8) {
        bits.push('1');
    }
    let scan: Vec<u8> = (0..bits.len())
        .step_by(8)
        .map(|at| u8::from_str_radix(&bits[at..at + 8], 2).unwrap())
        .collect();
    let adobe = adobe_transform.map_or(Vec::new(), |transform| {
        segment(0xEE, &[&b"Adobe\0\x64\0\0\0\0"[..], &[transform]].concat())
    });
    [
        vec![0xFF, 0xD8],
        adobe,
        segment(0xDB, &[&[0][..], &[8; 64]].concat()),
        segment(
            0xC0,
            &[&[8, 0, 8, 0, 8, 4][..], &components(&[0x11, 0])].concat(),
        ),
        one_code(0, 7),
        one_code(1, 0),
        segment(0xDA, &[&[4][..], &components(&[0]), &[0, 63, 0]].concat()),
        scan,
        vec![0xFF, 0xD9],
    ]
    .concat()
}

#[test]
fn a_cmyk_jpeg_decodes_to_the_samples_it_stores() {
    let stored = [228, 28, 198, 58];
    for adobe_transform in [None, Some(0)] {
        let jpeg = flat_cmyk_jpeg(stored, adobe_transform);
        let dict = image_dict(8, 8, b"DeviceCMYK", name(b"DCTDecode"));
        let decoded = decode_within_10s(&jpeg, dict).unwrap();
        assert_eq!(decoded.components, 4);
        assert_eq!(decoded.data, stored.repeat(64), "{adobe_transform:?}");
    }
}

#[test]
fn a_ycck_jpeg_decodes_to_cmyk() {
    let jpeg = flat_cmyk_jpeg([228, 198, 58, 28], Some(2));
    let dict = image_dict(8, 8, b"DeviceCMYK", name(b"DCTDecode"));
    let decoded = decode_within_10s(&jpeg, dict).unwrap();
    assert_eq!(decoded.data, [125, 1, 0, 28].repeat(64));
}

#[test]
fn rgba_len_is_the_rgba_byte_length_up_to_i32_max() {
    use justpdf_core::image::rgba_len;
    assert_eq!(rgba_len(8, 8), Some(256));
    // i32::MAX / 4 = 536_870_911 pixels.
    assert_eq!(rgba_len(536_870_911, 1), Some(2_147_483_644));
    assert_eq!(rgba_len(536_870_912, 1), None);
    assert_eq!(rgba_len(23_170, 23_170), Some(23_170 * 23_170 * 4));
    assert_eq!(rgba_len(23_171, 23_171), None);
    assert_eq!(rgba_len(0, 5), None);
    assert_eq!(rgba_len(5, 0), None);
    assert_eq!(rgba_len(u32::MAX, u32::MAX), None);
}

#[test]
fn a_jpeg_whose_header_is_too_large_is_refused_before_decoding() {
    // The 8×8 red JPEG with its SOF0 header claiming 30000 × 30000.
    let mut jpeg = red_8x8_jpeg();
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0x75, 0x30, 0x75, 0x30]);
    let dict = image_dict(8, 8, b"DeviceRGB", name(b"DCTDecode"));
    let started = std::time::Instant::now();
    assert!(decode_within_10s(&jpeg, dict).is_err());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

fn ccitt_parms(black_is_1: bool) -> PdfDict {
    let mut parms = PdfDict::new();
    parms.insert(b"K".to_vec(), PdfObject::Integer(0));
    parms.insert(b"Columns".to_vec(), PdfObject::Integer(8));
    parms.insert(b"BlackIs1".to_vec(), PdfObject::Bool(black_is_1));
    parms
}

#[test]
fn a_ccitt_image_whose_data_ends_early_is_completed_with_sample_0() {
    let mut dict = image_dict(8, 4, b"DeviceGray", name(b"CCITTFaxDecode"));
    dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(ccitt_parms(false)));
    let decoded = decode_within_10s(&TWO_G3_LINES, dict).unwrap();
    let line = [0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00];
    assert_eq!(decoded.data, [&line[..], &line, &[0x00; 16]].concat());
}

#[test]
fn under_black_is_1_after_flate_the_decoded_lines_swap_and_the_completion_stays_sample_0() {
    let filters = PdfObject::Array(vec![name(b"FlateDecode"), name(b"CCITTFaxDecode")]);
    let mut dict = image_dict(8, 4, b"DeviceGray", filters);
    dict.insert(
        b"DecodeParms".to_vec(),
        PdfObject::Array(vec![PdfObject::Null, PdfObject::Dict(ccitt_parms(true))]),
    );
    let decoded = decode_within_10s(&flate(&TWO_G3_LINES), dict).unwrap();
    let line = [0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(decoded.data, [&line[..], &line, &[0x00; 16]].concat());
}

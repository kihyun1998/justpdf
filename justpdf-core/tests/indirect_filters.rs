#[path = "common/encode.rs"]
mod encode;
#[path = "common/timeout.rs"]
mod timeout;

use justpdf_core::embedded_file::{extract_file, read_embedded_files};
use justpdf_core::image::decode_image;
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::{JustPdfError, PdfDocument};

use encode::{flate, red_8x8_jpeg, stream_obj};
use timeout::within_10s;

const PNG_UP_ROWS: [u8; 10] = [2, 1, 2, 3, 4, 2, 1, 1, 1, 1];
const SAMPLES: [u8; 8] = [1, 2, 3, 4, 2, 3, 4, 5];
const STREAM: u32 = 5;

fn file(plain: &[(u32, Vec<u8>)], packed: &[(u32, u32, u16)]) -> Vec<u8> {
    let numbers = plain.iter().map(|o| o.0).chain(packed.iter().map(|o| o.0));
    let xref_num = numbers.max().unwrap() + 1;
    let mut entries = vec![[0u8; 7]; xref_num as usize + 1];
    let entry = |kind: u8, second: u32, third: u16| {
        let mut e = [kind, 0, 0, 0, 0, 0, 0];
        e[1..5].copy_from_slice(&second.to_be_bytes());
        e[5..].copy_from_slice(&third.to_be_bytes());
        e
    };
    let mut out = b"%PDF-1.7\n".to_vec();
    for (num, body) in plain {
        entries[*num as usize] = entry(1, out.len() as u32, 0);
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    for (num, container, index) in packed {
        entries[*num as usize] = entry(2, *container, *index);
    }
    let xref = out.len();
    entries[xref_num as usize] = entry(1, xref as u32, 0);
    out.extend_from_slice(format!("{xref_num} 0 obj\n").as_bytes());
    out.extend_from_slice(&stream_obj(
        &format!("/Type /XRef /W [1 4 2] /Size {} /Root 1 0 R", xref_num + 1),
        &entries.concat(),
    ));
    out.extend_from_slice(format!("\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

fn doc_with(stream_entries: &str) -> PdfDocument {
    let bodies: [(u32, &[u8]); 9] = [
        (
            1,
            b"<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles << /Names [(a) 3 0 R] >> >> >>",
        ),
        (2, b"<< /Type /Pages /Kids [] /Count 0 >>"),
        (3, b"<< /Type /Filespec /F (a) /EF << /F 5 0 R >> >>"),
        (6, b"<< /Predictor 12 /Columns 4 >>"),
        (7, b"/FlateDecode"),
        (8, b"[<< /Predictor 12 /Columns 4 >>]"),
        (9, b"[/FlateDecode]"),
        (10, b"[6 0 R]"),
        (11, b"[7 0 R]"),
    ];
    let mut plain: Vec<(u32, Vec<u8>)> = bodies.map(|(n, b)| (n, b.to_vec())).into();
    let data = flate(&PNG_UP_ROWS);
    plain.push((STREAM, stream_obj(stream_entries, &data)));
    PdfDocument::from_bytes(file(&plain, &[])).unwrap()
}

fn r(obj_num: u32) -> IndirectRef {
    IndirectRef {
        obj_num,
        gen_num: 0,
    }
}

fn the_stream(doc: &PdfDocument) -> (PdfDict, Vec<u8>) {
    match doc.resolve(&r(STREAM)).unwrap() {
        PdfObject::Stream { dict, data } => (dict, data),
        other => panic!("object {STREAM} is {other:?}"),
    }
}

fn by_decode_stream(entries: &str) -> Vec<u8> {
    let doc = doc_with(entries);
    let (dict, data) = the_stream(&doc);
    doc.decode_stream(&dict, &data).unwrap()
}

fn by_font_program(entries: &str) -> Vec<u8> {
    doc_with(entries)
        .font_program(&r(STREAM))
        .unwrap()
        .data
        .to_vec()
}

fn by_extract_file(entries: &str) -> Vec<u8> {
    let doc = doc_with(entries);
    let files = read_embedded_files(&doc).unwrap();
    extract_file(&doc, &files[0]).unwrap()
}

fn by_decode_image(entries: &str) -> Vec<u8> {
    let doc = doc_with(&format!(
        "/Subtype /Image /Width 4 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray {entries}"
    ));
    let (dict, data) = the_stream(&doc);
    decode_image(&data, &dict, &doc).unwrap().data
}

fn assert_reads_as(decode: fn(&str) -> Vec<u8>) {
    let direct_parms = "<< /Predictor 12 /Columns 4 >>";
    for parms in ["6 0 R", "[6 0 R]", "8 0 R", "10 0 R"] {
        let entries = format!("/Filter /FlateDecode /DecodeParms {parms}");
        assert_eq!(decode(&entries), SAMPLES, "{entries}");
    }
    for filter in ["7 0 R", "[7 0 R]", "9 0 R", "11 0 R"] {
        let entries = format!("/Filter {filter} /DecodeParms {direct_parms}");
        assert_eq!(decode(&entries), SAMPLES, "{entries}");
    }
    for parms in ["15 0 R", "[15 0 R]", "7 0 R", "5 0 R"] {
        let entries = format!("/Filter /FlateDecode /DecodeParms {parms}");
        assert_eq!(decode(&entries), PNG_UP_ROWS, "{entries}");
    }
}

#[test]
fn decode_stream_reads_filters_given_by_reference() {
    assert_reads_as(by_decode_stream);
}

#[test]
fn font_program_reads_filters_given_by_reference() {
    assert_reads_as(by_font_program);
}

#[test]
fn extract_file_reads_filters_given_by_reference() {
    assert_reads_as(by_extract_file);
}

#[test]
fn decode_image_reads_filters_given_by_reference() {
    assert_reads_as(by_decode_image);
}

#[test]
fn decode_image_picks_the_codec_from_a_filter_given_by_reference() {
    let jpeg = red_8x8_jpeg();
    let decode = |filter: &str| {
        let entries =
            format!("/Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB /Filter {filter}");
        let plain = vec![
            (1, b"<< /Type /Catalog >>".to_vec()),
            (STREAM, stream_obj(&entries, &jpeg)),
            (7, b"/DCTDecode".to_vec()),
        ];
        let doc = PdfDocument::from_bytes(file(&plain, &[])).unwrap();
        let (dict, data) = the_stream(&doc);
        decode_image(&data, &dict, &doc).unwrap().data
    };
    let direct = decode("/DCTDecode");
    assert_eq!(direct.len(), 8 * 8 * 3);
    assert_eq!(decode("7 0 R"), direct);
    assert_eq!(decode("[7 0 R]"), direct);
}

fn packed_stream(bodies: &[&str]) -> (String, String, Vec<u8>) {
    let mut index = String::new();
    let mut content = String::new();
    for body in bodies {
        index += &format!("0 {} ", content.len());
        content += body;
        content.push(' ');
    }
    let payload = format!("{index}{content}").into_bytes();
    let mut row = vec![1u8];
    let mut left = 0u8;
    for byte in &payload {
        row.push(byte.wrapping_sub(left));
        left = *byte;
    }
    (
        format!("/Type /ObjStm /N {} /First {}", bodies.len(), index.len()),
        format!("<< /Predictor 11 /Columns {} >>", payload.len()),
        flate(&row),
    )
}

fn catalog() -> (u32, Vec<u8>) {
    (1, b"<< /Type /Catalog >>".to_vec())
}

#[test]
fn an_object_stream_reads_filters_given_by_reference() {
    let (entries, parms, data) = packed_stream(&["42"]);
    for (filter, given) in [
        ("7 0 R", "6 0 R"),
        ("[7 0 R]", "[6 0 R]"),
        ("9 0 R", "10 0 R"),
    ] {
        let plain = vec![
            catalog(),
            (
                STREAM,
                stream_obj(
                    &format!("{entries} /Filter {filter} /DecodeParms {given}"),
                    &data,
                ),
            ),
            (6, parms.clone().into_bytes()),
            (7, b"/FlateDecode".to_vec()),
            (9, b"[7 0 R]".to_vec()),
            (10, b"[6 0 R]".to_vec()),
        ];
        let doc = PdfDocument::from_bytes(file(&plain, &[(20, STREAM, 0)])).unwrap();
        assert_eq!(
            doc.resolve(&r(20)).unwrap(),
            PdfObject::Integer(42),
            "/Filter {filter} /DecodeParms {given}"
        );
    }
}

#[test]
fn two_object_streams_may_name_their_filter_by_the_same_object() {
    let (outer, outer_parms, outer_data) = packed_stream(&["42"]);
    let (inner, inner_parms, inner_data) = packed_stream(&[&outer_parms]);
    let plain = vec![
        catalog(),
        (
            STREAM,
            stream_obj(
                &format!("{outer} /Filter 7 0 R /DecodeParms 21 0 R"),
                &outer_data,
            ),
        ),
        (
            6,
            stream_obj(
                &format!("{inner} /Filter 7 0 R /DecodeParms {inner_parms}"),
                &inner_data,
            ),
        ),
        (7, b"/FlateDecode".to_vec()),
    ];
    let packed = [(20, STREAM, 0), (21, 6, 0)];
    let doc = PdfDocument::from_bytes(file(&plain, &packed)).unwrap();
    assert_eq!(doc.resolve(&r(20)).unwrap(), PdfObject::Integer(42));
}

#[test]
fn an_object_stream_whose_filter_leads_back_to_it_reads_it_as_missing() {
    let content = b"0 0 0 3 42 /FlateDecode";
    let holding = |entries: &str, data: &[u8]| {
        stream_obj(&format!("/Type /ObjStm /N 2 /First 8 {entries}"), data)
    };
    let own = vec![
        catalog(),
        (
            STREAM,
            holding("/Filter 21 0 R /DecodeParms [21 0 R]", content),
        ),
    ];
    let own = file(&own, &[(20, STREAM, 0), (21, STREAM, 1)]);
    let round = vec![
        catalog(),
        (STREAM, holding("/Filter [22 0 R]", &flate(content))),
        (6, holding("/Filter 21 0 R", content)),
    ];
    let round = file(&round, &[(20, STREAM, 0), (21, STREAM, 1), (22, 6, 1)]);
    for (what, bytes) in [("its own object", own), ("a cycle of two", round)] {
        let resolved = within_10s(what, move || {
            let doc = PdfDocument::from_bytes(bytes).unwrap();
            doc.resolve(&r(20)).unwrap()
        });
        assert_eq!(resolved, PdfObject::Integer(42), "{what}");
    }
}

#[test]
fn an_object_stream_reads_a_filter_of_another_generation_as_missing() {
    let plain = vec![
        catalog(),
        (
            STREAM,
            stream_obj("/Type /ObjStm /N 1 /First 4 /Filter 7 1 R", b"0 0 42"),
        ),
        (7, b"/FlateDecode".to_vec()),
    ];
    let doc = PdfDocument::from_bytes(file(&plain, &[(20, STREAM, 0)])).unwrap();
    assert_eq!(doc.resolve(&r(20)).unwrap(), PdfObject::Integer(42));
}

#[test]
fn more_than_eight_references_in_one_array_are_an_error() {
    let crypts = |n: usize| "12 0 R ".repeat(n);
    let read = |filter: &str| {
        let plain = vec![
            catalog(),
            (
                STREAM,
                stream_obj(&format!("/Filter {filter}"), &flate(&SAMPLES)),
            ),
            (7, b"/FlateDecode".to_vec()),
            (9, format!("[{}7 0 R]", crypts(8)).into_bytes()),
            (12, b"/Crypt".to_vec()),
        ];
        let doc = PdfDocument::from_bytes(file(&plain, &[])).unwrap();
        let (dict, data) = the_stream(&doc);
        doc.decode_stream(&dict, &data)
    };
    assert_eq!(read(&format!("[{}7 0 R]", crypts(7))).unwrap(), SAMPLES);
    for filter in [format!("[{}7 0 R]", crypts(8)), "9 0 R".to_string()] {
        assert!(
            matches!(read(&filter), Err(JustPdfError::LimitExceeded { .. })),
            "/Filter {filter}"
        );
    }
}

fn nested_object_streams(count: u32) -> PdfDocument {
    let mut plain = vec![catalog()];
    let mut packed = Vec::new();
    for i in 0..count {
        let filter = if i + 1 < count {
            format!("/Filter {} 0 R", 10 + 2 * (i + 1))
        } else {
            String::new()
        };
        plain.push((
            11 + 2 * i,
            stream_obj(
                &format!("/Type /ObjStm /N 1 /First 4 {filter}"),
                b"0 0 /Crypt",
            ),
        ));
        packed.push((10 + 2 * i, 11 + 2 * i, 0));
    }
    PdfDocument::from_bytes(file(&plain, &packed)).unwrap()
}

#[test]
fn object_streams_nested_past_the_limit_by_their_filters_are_an_error() {
    let doc = nested_object_streams(16);
    assert_eq!(
        doc.resolve(&r(10)).unwrap(),
        PdfObject::Name(b"Crypt".to_vec())
    );

    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            for count in [17, 3000] {
                let doc = nested_object_streams(count);
                let mut dict = PdfDict::new();
                dict.insert(b"Filter".to_vec(), PdfObject::Reference(r(10)));
                for result in [
                    doc.resolve(&r(10)).map(|_| ()),
                    doc.decode_stream(&dict, b"data").map(|_| ()),
                ] {
                    assert!(
                        matches!(result, Err(JustPdfError::LimitExceeded { .. })),
                        "{count} object streams: {result:?}"
                    );
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn object_streams_that_fail_are_not_read_again_on_every_path_to_them() {
    const LEN: u32 = 14;
    let mut plain = vec![catalog()];
    let mut packed = Vec::new();
    for i in 0..LEN {
        let next = 10 + 5 * (i + 1);
        let refs: String = (next..next + 4).map(|n| format!("{n} 0 R ")).collect();
        let entries = format!("/Type /ObjStm /N 4 /First 16 /Filter [/FlateDecode {refs}]");
        let stream = 14 + 5 * i;
        plain.push((stream, stream_obj(&entries, b"not Flate data")));
        packed.extend((0..4).map(|k| (10 + 5 * i + k, stream, k as u16)));
    }
    let bytes = file(&plain, &packed);
    let failed = within_10s("a chain of failing object streams", move || {
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        doc.resolve(&r(10)).is_err()
    });
    assert!(failed);
}

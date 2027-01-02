#[path = "common/fixture.rs"]
mod fixture;
#[path = "common/sections.rs"]
mod sections;
#[path = "common/signer.rs"]
mod signer;

use fixture::fixture;
use justpdf_core::PdfDocument;
use justpdf_core::sign::{SigningOptions, sign_pdf, verify_all_signatures};
use justpdf_core::text::extract_all_text_string;
use justpdf_core::writer::modify::{DocumentModifier, incremental_save};
use justpdf_core::xref::find_startxref;
use sections::{Compressed, Entry, File, Free, InUse};
use signer::{CERT, KEY};

const PAGE: u32 = 3;
const CONTENT: u32 = 4;
const CONTAINER: u32 = 5;
const SECTION: u32 = 6;
const AFTER_THE_SECTION: u32 = 9;

#[derive(Clone, Copy, Debug)]
enum CountedFrom {
    Header,
    Byte0,
}
use CountedFrom::{Byte0, Header};

type Entries = Vec<(u32, Entry)>;
type Shape = (&'static str, fn(&mut File) -> usize);

const SHAPES: [Shape; 5] = [
    ("table", table),
    ("xref stream", xref_stream),
    ("table with /Prev", updated_table),
    ("xref stream with /Prev", updated_xref_stream),
    ("hybrid", hybrid),
];

const STREAM_SHAPES: [Shape; 2] = [
    ("xref stream", xref_stream),
    ("xref stream with /Prev", updated_xref_stream),
];

fn content(file: &mut File, text: &str) -> (u32, Entry) {
    let show = |text| {
        let shown = format!("BT /F1 12 Tf 10 50 Td ({text}) Tj ET");
        let length = shown.len();
        format!("<< /Length {length} >>\nstream\n{shown}\nendstream")
    };
    let listed = file.object(CONTENT, &show(text));
    file.object(CONTENT, &show("unlisted, found by its header"));
    (CONTENT, InUse(listed))
}

const PAGE_DICT: &str = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
     /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>";

fn catalog_and_pages(file: &mut File) -> Entries {
    let catalog = file.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
    let pages = file.object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    vec![(0, Free), (1, InUse(catalog)), (2, InUse(pages))]
}

fn packed_page(file: &mut File) -> Entries {
    let container = file.object_stream(CONTAINER, PAGE, PAGE_DICT);
    let page = Compressed {
        container: CONTAINER,
        index: 0,
    };
    vec![(PAGE, page), (CONTAINER, InUse(container))]
}

fn table_showing(file: &mut File, text: &str) -> usize {
    let mut entries = catalog_and_pages(file);
    entries.push((PAGE, InUse(file.object(PAGE, PAGE_DICT))));
    entries.push(content(file, text));
    file.table(&entries, "")
}

fn xref_stream_showing(file: &mut File, text: &str) -> usize {
    let mut entries = catalog_and_pages(file);
    entries.extend(packed_page(file));
    entries.push(content(file, text));
    file.xref_stream(SECTION, &entries, "/Root 1 0 R")
}

fn table(file: &mut File) -> usize {
    table_showing(file, "right")
}

fn xref_stream(file: &mut File) -> usize {
    xref_stream_showing(file, "right")
}

fn updated_table(file: &mut File) -> usize {
    let first = table_showing(file, "old");
    let update = content(file, "right");
    file.table(&[update], &format!("/Prev {first}"))
}

fn updated_xref_stream(file: &mut File) -> usize {
    let first = xref_stream_showing(file, "old");
    let update = content(file, "right");
    file.xref_stream(
        SECTION + 1,
        &[update],
        &format!("/Root 1 0 R /Prev {first}"),
    )
}

fn hybrid(file: &mut File) -> usize {
    let mut entries = catalog_and_pages(file);
    entries.push(content(file, "right"));
    let hidden = packed_page(file);
    let hidden = file.xref_stream(SECTION, &hidden, "");
    file.table(&entries, &format!("/XRefStm {hidden}"))
}

fn with_leading(
    length: usize,
    counted_from: CountedFrom,
    shape: impl Fn(&mut File) -> usize,
) -> Vec<u8> {
    let leading = vec![b' '; length];
    let mut file = File::new();
    if let Byte0 = counted_from {
        file.bytes.splice(0..0, leading.iter().copied());
    }
    let startxref = shape(&mut file);
    let bytes = file.finish(startxref);
    match counted_from {
        Header => [leading, bytes].concat(),
        Byte0 => bytes,
    }
}

fn landing_from_the_header_on_another_object(
    line_breaks: usize,
    shape: fn(&mut File) -> usize,
) -> Vec<u8> {
    let mut file = File::new();
    let section = shape(&mut file);
    let length = file.bytes.len() - section - line_breaks;
    let pdf = with_leading(length, Byte0, |file| {
        let section = shape(file);
        file.object(AFTER_THE_SECTION, "null");
        section
    });
    let from_the_header = length + find_startxref(&pdf).unwrap();
    let landing = format!("{}{AFTER_THE_SECTION} 0 obj", "\n".repeat(line_breaks));
    assert!(pdf[from_the_header..].starts_with(landing.as_bytes()));
    pdf
}

fn at_the_line_break(length: usize, shape: fn(&mut File) -> usize) -> Vec<u8> {
    let pdf = with_leading(length, Header, |file| shape(file) - 1);
    assert_eq!(pdf[length + find_startxref(&pdf).unwrap()], b'\n');
    pdf
}

fn text_of(pdf: &[u8]) -> Result<String, String> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).map_err(|e| e.to_string())?;
    let text = extract_all_text_string(&doc).map_err(|e| e.to_string())?;
    Ok(text.trim().to_string())
}

fn assert_all_read_right(files: impl IntoIterator<Item = (String, Vec<u8>)>) {
    let wrong: Vec<String> = files
        .into_iter()
        .map(|(name, pdf)| (name, text_of(&pdf)))
        .filter(|(_, text)| text.as_deref() != Ok("right"))
        .map(|(name, text)| format!("{name}: {text:?}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_file_opens_whether_it_counts_from_its_header_or_from_byte_0() {
    let mut files = Vec::new();
    for (name, shape) in SHAPES {
        for length in [0, 1, 100, 1000] {
            for counted_from in [Header, Byte0] {
                files.push((
                    format!("{name}, {length}, {counted_from:?}"),
                    with_leading(length, counted_from, shape),
                ));
            }
        }
    }
    assert_all_read_right(files);
}

#[test]
fn a_file_counted_from_byte_0_opens_where_the_header_gives_another_object() {
    let mut files = Vec::new();
    for (name, shape) in SHAPES {
        for line_breaks in [0, 1] {
            files.push((
                format!("{name}, {line_breaks} line breaks before the object"),
                landing_from_the_header_on_another_object(line_breaks, shape),
            ));
        }
    }
    assert_all_read_right(files);
}

#[test]
fn a_startxref_at_the_line_break_before_an_xref_stream_counts_from_the_header() {
    let mut files = Vec::new();
    for (name, shape) in STREAM_SHAPES {
        for length in [0, 1, 5, 100, 1000] {
            files.push((
                format!("{name}, {length}"),
                at_the_line_break(length, shape),
            ));
        }
    }
    assert_all_read_right(files);
}

#[test]
fn an_encrypted_file_with_leading_bytes_opens_and_decrypts() {
    for length in [1, 100] {
        let pdf = [vec![b' '; length], fixture("aes256_r5_empty_user.pdf")].concat();
        assert_eq!(
            text_of(&pdf).as_deref(),
            Ok("R5 secret text"),
            "{length} bytes"
        );
    }
}

type Write = fn(&[u8]) -> Vec<u8>;

fn saved(pdf: &[u8]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    modifier.set_info(b"Title", "saved");
    incremental_save(&doc, modifier).unwrap()
}

fn signed(pdf: &[u8]) -> Vec<u8> {
    sign_pdf(pdf, KEY, &[CERT], &SigningOptions::default()).unwrap()
}

fn updated(case: &str, pdf: &[u8], write: Write, signatures: usize, origin: usize) -> Vec<u8> {
    let written = write(pdf);
    assert!(written.starts_with(pdf), "{case}");
    assert_eq!(text_of(&written).as_deref(), Ok("right"), "{case}");
    let doc = PdfDocument::from_bytes(written.clone()).unwrap();
    assert!(doc.raw_data() == written, "{case}");
    assert_eq!(doc.xref.origin, origin, "{case}");
    let results = verify_all_signatures(&doc).unwrap();
    assert_eq!(results.len(), signatures, "{case}");
    for result in results {
        assert!(result.digest_valid, "{case}: {:?}", result.validity);
        assert!(result.signature_valid, "{case}: {:?}", result.validity);
    }
    written
}

#[test]
fn a_save_and_a_signature_keep_every_byte_and_open_again() {
    for (name, shape) in SHAPES {
        for (counted_from, origin) in [(Header, 100), (Byte0, 0)] {
            let mut file = with_leading(100, counted_from, shape);
            let steps: [(&str, Write, usize); 4] = [
                ("signed", signed, 1),
                ("then saved", saved, 1),
                ("then signed again", signed, 2),
                ("then saved again", saved, 2),
            ];
            for (step, write, signatures) in steps {
                let case = format!("{name}, {counted_from:?}, {step}");
                file = updated(&case, &file, write, signatures, origin);
            }
        }
    }
}

#[test]
fn a_save_and_a_signature_count_from_the_origin_the_file_opened_with() {
    for (name, pdf, origin) in [
        (
            "table, the header gives another object",
            landing_from_the_header_on_another_object(0, table),
            0,
        ),
        (
            "xref stream, the header gives another object",
            landing_from_the_header_on_another_object(0, xref_stream),
            0,
        ),
        (
            "xref stream, startxref at the line break",
            at_the_line_break(100, xref_stream),
            100,
        ),
    ] {
        updated(&format!("{name}, saved"), &pdf, saved, 0, origin);
        updated(&format!("{name}, signed"), &pdf, signed, 1, origin);
    }
}

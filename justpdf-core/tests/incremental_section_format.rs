#[path = "common/fixture.rs"]
mod fixture;
#[path = "common/sections.rs"]
mod sections;
#[path = "common/signer.rs"]
mod signer;

use fixture::fixture;
use justpdf_core::PdfDocument;
use justpdf_core::error::JustPdfError;
use justpdf_core::page::collect_pages;
use justpdf_core::sign::{SigningOptions, sign_pdf, verify_all_signatures};
use justpdf_core::text::extract_all_text_string;
use justpdf_core::writer::modify::{DocumentModifier, incremental_save};
use justpdf_core::xref::{XrefEntry, find_startxref};
use sections::{Compressed, Entry, File, Free, InUse};
use signer::{CERT, KEY};

const CATALOG: (u32, &str) = (1, "<< /Type /Catalog /Pages 2 0 R >>");
const PAGES: (u32, &str) = (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
const PAGE: (u32, &str) = (
    3,
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 5 0 R /Resources 4 0 R >>",
);
const RESOURCES: (u32, &str) = (
    4,
    "<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
);
const OBJECTS: [(u32, &str); 4] = [CATALOG, PAGES, PAGE, RESOURCES];
const CONTENT: u32 = 5;
const FIRST_CONTAINER: u32 = 6;
const SECTION: u32 = 10;
const ROOT: &str = "/Root 1 0 R /Custom /Kept";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Table,
    Stream,
}
use Format::{Stream, Table};

fn content(file: &mut File) -> (u32, Entry) {
    let shown = "BT /F1 12 Tf 10 50 Td (right) Tj ET";
    let length = shown.len();
    let body = format!("<< /Length {length} >>\nstream\n{shown}\nendstream");
    (CONTENT, InUse(file.object(CONTENT, &body)))
}

fn plain(file: &mut File, objects: &[(u32, &str)]) -> Vec<(u32, Entry)> {
    objects
        .iter()
        .map(|(num, body)| (*num, InUse(file.object(*num, body))))
        .collect()
}

fn packed(file: &mut File, objects: &[(u32, &str)]) -> Vec<(u32, Entry)> {
    (FIRST_CONTAINER..)
        .zip(objects)
        .flat_map(|(container, (num, body))| {
            let at = file.object_stream(container, *num, body);
            let member = Compressed {
                container,
                index: 0,
            };
            [(*num, member), (container, InUse(at))]
        })
        .collect()
}

fn table_section(file: &mut File) -> usize {
    let mut entries = plain(file, &OBJECTS);
    entries.extend([(0, Free), content(file)]);
    file.table(&entries, "/Custom /Kept")
}

fn stream_section(file: &mut File, is_packed: impl Fn(u32) -> bool) -> usize {
    let (inside, outside): (Vec<_>, Vec<_>) =
        OBJECTS.into_iter().partition(|(num, _)| is_packed(*num));
    let mut entries = plain(file, &outside);
    entries.extend(packed(file, &inside));
    entries.extend([(0, Free), content(file)]);
    file.xref_stream(SECTION, &entries, ROOT)
}

fn pdf(sections: impl Fn(&mut File) -> usize) -> Vec<u8> {
    let mut file = File::new();
    let newest = sections(&mut file);
    file.finish(newest)
}

fn stream_source(is_packed: impl Fn(u32) -> bool) -> Vec<u8> {
    pdf(|file| stream_section(file, &is_packed))
}

fn hybrid_source() -> Vec<u8> {
    pdf(|file| {
        let mut entries = plain(file, &[CATALOG, PAGE, RESOURCES]);
        entries.extend([(0, Free), content(file)]);
        let hidden = packed(file, &[PAGES]);
        let hidden = file.xref_stream(SECTION, &hidden, "");
        file.table(&entries, &format!("/Custom /Kept /XRefStm {hidden}"))
    })
}

fn table_then_stream() -> Vec<u8> {
    pdf(|file| {
        let first = table_section(file);
        let update = content(file);
        file.xref_stream(SECTION, &[update], &format!("{ROOT} /Prev {first}"))
    })
}

fn stream_then_table() -> Vec<u8> {
    pdf(|file| {
        let first = stream_section(file, |_| true);
        let update = content(file);
        file.table(&[update], &format!("/Custom /Kept /Prev {first}"))
    })
}

fn newest_format(pdf: &[u8]) -> Format {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let section = &pdf[doc.xref.origin + find_startxref(pdf).unwrap()..];
    if section.starts_with(b"xref\n") {
        return Table;
    }
    assert_eq!(doc.trailer().get_name(b"Type"), Some(b"XRef".as_slice()));
    Stream
}

fn assert_entries_point_at_their_objects(case: &str, pdf: &[u8]) {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    for (num, entry) in &doc.xref.entries {
        if let XrefEntry::InUse { offset, gen_num } = entry {
            let at = doc.xref.origin + *offset as usize;
            let header = format!("{num} {gen_num} obj");
            assert!(
                pdf[at..].starts_with(header.as_bytes()),
                "{case}: {header} is not at {at}"
            );
        }
    }
}

type Write = fn(&[u8]) -> Vec<u8>;

fn saved(pdf: &[u8]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let nth = format!("save over {} bytes", pdf.len());
    modifier.set_info(b"Title", &nth);
    incremental_save(&doc, modifier).unwrap()
}

fn signed(pdf: &[u8]) -> Vec<u8> {
    sign_pdf(pdf, KEY, &[CERT], &SigningOptions::default()).unwrap()
}

const WRITES: [(&str, Write); 2] = [("saved", saved), ("signed", signed)];

fn assert_opens_right(case: &str, written: &[u8], source: &[u8], signatures: usize) {
    assert!(written.starts_with(source), "{case}");
    assert_entries_point_at_their_objects(case, written);
    let doc = PdfDocument::from_bytes(written.to_vec()).unwrap();
    assert_eq!(
        extract_all_text_string(&doc).unwrap().trim(),
        "right",
        "{case}"
    );
    assert_eq!(
        doc.trailer().get_name(b"Custom"),
        Some(b"Kept".as_slice()),
        "{case}"
    );
    let results = verify_all_signatures(&doc).unwrap();
    assert_eq!(results.len(), signatures, "{case}");
    for result in results {
        assert!(result.digest_valid, "{case}: {:?}", result.validity);
        assert!(result.signature_valid, "{case}: {:?}", result.validity);
    }
}

#[test]
fn a_save_and_a_signature_append_the_format_of_the_newest_section() {
    for (shape, source, format) in [
        ("table", pdf(table_section), Table),
        ("hybrid", hybrid_source(), Table),
        ("table after xref stream", stream_then_table(), Table),
        ("xref stream", stream_source(|_| false), Stream),
        ("xref stream after table", table_then_stream(), Stream),
    ] {
        let after_100_bytes = [vec![b' '; 100], source.clone()].concat();
        for source in [source, after_100_bytes] {
            for (signatures, (write_name, write)) in WRITES.into_iter().enumerate() {
                let case = format!("{shape}, {write_name}, {} bytes", source.len());
                let written = write(&source);
                assert_eq!(newest_format(&written), format, "{case}");
                assert_opens_right(&case, &written, &source, signatures);
            }
        }
    }
}

#[test]
fn a_file_with_its_page_tree_in_object_streams_opens_after_each_of_several_updates() {
    let sources = OBJECTS
        .map(|(num, _)| (format!("object {num} packed"), stream_source(|n| n == num)))
        .into_iter()
        .chain([("all packed".to_string(), stream_source(|_| true))]);
    for (name, source) in sources {
        let steps: [(&str, Write, usize); 5] = [
            ("saved", saved, 0),
            ("then signed", signed, 1),
            ("then saved again", saved, 1),
            ("then signed again", signed, 2),
            ("then saved a third time", saved, 2),
        ];
        let mut file = source;
        for (step, write, signatures) in steps {
            let case = format!("{name}, {step}");
            let written = write(&file);
            assert_eq!(newest_format(&written), Stream, "{case}");
            assert_opens_right(&case, &written, &file, signatures);
            file = written;
        }
    }
}

fn saved_after_garbage_collection(pdf: &[u8]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let copied = modifier.writer().objects.len();
    modifier.garbage_collect();
    assert!(modifier.writer().objects.len() < copied);
    incremental_save(&doc, modifier).unwrap()
}

#[test]
fn a_save_with_no_garbage_left_to_free_returns_the_file_unchanged() {
    let once_saved = saved(&stream_source(|_| true));
    for source in [signed(&once_saved), once_saved] {
        let cleaned = saved_after_garbage_collection(&source);
        let again = saved_after_garbage_collection(&cleaned);
        assert!(
            again == cleaned,
            "{} bytes became {}",
            cleaned.len(),
            again.len()
        );
    }
}

#[test]
fn garbage_collection_before_a_table_frees_the_xref_stream_of_an_earlier_section() {
    let source = pdf(|file| {
        let mut entries = plain(file, &OBJECTS);
        let update = content(file);
        entries.extend([(0, Free), update, (SECTION, InUse(file.bytes.len()))]);
        let first = file.xref_stream(SECTION, &entries, ROOT);
        file.table(&[update], &format!("/Custom /Kept /Prev {first}"))
    });

    let written = saved_after_garbage_collection(&source);

    assert_eq!(newest_format(&written), Table);
    let doc = PdfDocument::from_bytes(written).unwrap();
    assert!(matches!(
        doc.xref.get(SECTION),
        Some(XrefEntry::Free {
            next_free: 0,
            gen_num: 65535
        })
    ));
}

#[test]
fn the_appended_xref_stream_takes_a_number_no_object_has() {
    let source = pdf(|file| {
        let mut entries = plain(file, &OBJECTS);
        entries.extend([(0, Free), content(file), (15, Free)]);
        file.xref_stream(SECTION, &entries, ROOT)
    });
    for (case, write) in WRITES {
        let written = write(&source);
        let doc = PdfDocument::from_bytes(written.clone()).unwrap();
        let startxref = find_startxref(&written).unwrap();
        let at_startxref: Vec<u32> = doc
            .xref
            .entries
            .iter()
            .filter(|(_, entry)| {
                matches!(entry, XrefEntry::InUse { offset, .. } if *offset as usize == startxref)
            })
            .map(|(num, _)| *num)
            .collect();
        assert_eq!(at_startxref, [16], "{case}");
        assert_eq!(doc.trailer().get_i64(b"Size"), Some(20), "{case}");
    }
}

#[test]
fn an_update_of_a_file_that_leaves_no_number_for_its_xref_stream_is_an_error() {
    for highest in [u32::MAX - 1, u32::MAX] {
        let source = pdf(|file| {
            let mut entries = plain(file, &OBJECTS);
            entries.extend([(0, Free), content(file), (highest, Free)]);
            file.xref_stream(SECTION, &entries, ROOT)
        });
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "a new title");
        for result in [
            incremental_save(&doc, modifier),
            sign_pdf(&source, KEY, &[CERT], &SigningOptions::default()),
        ] {
            assert!(
                matches!(result, Err(JustPdfError::InvalidXref { .. })),
                "{highest}"
            );
        }
    }
}

#[test]
fn a_save_over_an_encrypted_file_appends_a_plain_xref_stream() {
    for name in [
        "objstm_string_r3.pdf",
        "objstm_string_r4.pdf",
        "objstm_string_r6.pdf",
    ] {
        let source = fixture(name);
        assert_eq!(newest_format(&source), Stream, "{name}");
        let open = |pdf: &[u8]| {
            let mut doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
            doc.authenticate(b"user").unwrap();
            doc
        };
        let doc = open(&source);
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "a new title");

        let written = incremental_save(&doc, modifier).unwrap();

        assert_eq!(newest_format(&written), Stream, "{name}");
        assert_entries_point_at_their_objects(name, &written);
        let reopened = open(&written);
        assert_eq!(
            extract_all_text_string(&reopened).unwrap(),
            extract_all_text_string(&doc).unwrap(),
            "{name}"
        );
        assert_eq!(
            collect_pages(&reopened).unwrap().len(),
            collect_pages(&doc).unwrap().len(),
            "{name}"
        );
        let info = reopened.trailer().get_ref(b"Info").unwrap();
        let info = reopened.resolve(info).unwrap();
        assert_eq!(
            info.as_dict().unwrap().get_string(b"Title"),
            Some(b"a new title".as_slice()),
            "{name}"
        );
    }
}

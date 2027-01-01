//! Hybrid-reference files: a classic xref table whose trailer points at a
//! hidden xref stream with `/XRefStm` (ISO 32000-2 §7.5.8.4, #53).

#[path = "common/hybrid.rs"]
mod hybrid;
#[path = "common/sections.rs"]
mod sections;
#[path = "common/timeout.rs"]
mod timeout;

use hybrid::{PAGE, hidden_page};
use justpdf_core::page::collect_pages;
use justpdf_core::writer::modify::{DocumentModifier, incremental_save};
use justpdf_core::{IndirectRef, PdfDocument, PdfObject};
use sections::{Entry, File, Free, InUse};
use timeout::within_10s;

const PROBE: u32 = 10;

fn read(doc: &PdfDocument, obj_num: u32) -> PdfObject {
    let gen_num = 0;
    doc.resolve(&IndirectRef { obj_num, gen_num }).unwrap()
}

fn text(value: &str) -> PdfObject {
    PdfObject::String(value.as_bytes().to_vec())
}

fn file_with_catalog() -> (File, (u32, Entry)) {
    let mut file = File::new();
    let catalog = file.object(1, "<< /Type /Catalog /Pages 2 0 R >>");
    (file, (1, InUse(catalog)))
}

#[test]
fn a_page_only_in_the_hidden_stream_is_found() {
    for listed in [None, Some(Free), Some(InUse(0))] {
        let doc = PdfDocument::from_bytes(hidden_page(listed)).unwrap();
        assert_eq!(collect_pages(&doc).unwrap().len(), 1);
    }
}

#[test]
fn an_in_use_table_entry_wins_over_the_hidden_stream() {
    let (mut file, catalog) = file_with_catalog();
    let in_table = file.object(PROBE, "(table)");
    let in_hidden = file.object(PROBE, "(hidden)");
    let hidden = file.xref_stream(6, &[(PROBE, InUse(in_hidden))], "");
    let startxref = file.table(
        &[catalog, (PROBE, InUse(in_table))],
        &format!("/XRefStm {hidden}"),
    );
    let doc = PdfDocument::from_bytes(file.finish(startxref)).unwrap();
    assert_eq!(read(&doc, PROBE), text("table"));
}

#[test]
fn the_hidden_stream_wins_over_an_earlier_section() {
    for listed in [None, Some(Free)] {
        let (mut file, catalog) = file_with_catalog();
        let old = file.object(PROBE, "(old)");
        let only_old = file.object(PROBE + 1, "(only old)");
        let new = file.object(PROBE, "(hidden)");
        let prev = file.table(
            &[catalog, (PROBE, InUse(old)), (PROBE + 1, InUse(only_old))],
            "",
        );
        let hidden = file.xref_stream(6, &[(PROBE, InUse(new))], "");
        let table: Vec<_> = listed.map(|entry| (PROBE, entry)).into_iter().collect();
        let startxref = file.table(&table, &format!("/XRefStm {hidden} /Prev {prev}"));
        let doc = PdfDocument::from_bytes(file.finish(startxref)).unwrap();
        assert_eq!(read(&doc, PROBE), text("hidden"));
        assert_eq!(read(&doc, PROBE + 1), text("only old"));
    }
}

#[test]
fn a_free_entry_of_a_later_section_hides_the_hidden_stream() {
    let (mut file, catalog) = file_with_catalog();
    let deleted = file.object(PROBE, "(deleted)");
    let hidden = file.xref_stream(6, &[(PROBE, InUse(deleted))], "");
    let prev = file.table(&[catalog], &format!("/XRefStm {hidden}"));
    let other = file.xref_stream(7, &[], "");
    let startxref = file.table(&[(PROBE, Free)], &format!("/XRefStm {other} /Prev {prev}"));
    let doc = PdfDocument::from_bytes(file.finish(startxref)).unwrap();
    assert_eq!(read(&doc, PROBE), PdfObject::Null);
}

#[test]
fn a_hidden_stream_that_cannot_be_read_is_skipped() {
    let (mut file, catalog) = file_with_catalog();
    let old = file.object(PROBE, "(old)");
    let no_widths = file.object(7, "<< /Length 1 >>\nstream\nx\nendstream");
    let prev = file.table(&[catalog, (PROBE, InUse(old))], "");
    let own = file.bytes.len();
    for target in [
        i64::MAX,
        i64::MIN,
        -1,
        0,
        1_000_000,
        old as i64,
        no_widths as i64,
        prev as i64,
        own as i64,
    ] {
        let mut file = File {
            bytes: file.bytes.clone(),
        };
        let startxref = file.table(&[], &format!("/XRefStm {target} /Prev {prev}"));
        let doc = PdfDocument::from_bytes(file.finish(startxref))
            .unwrap_or_else(|e| panic!("/XRefStm {target}: {e}"));
        assert_eq!(read(&doc, PROBE), text("old"), "/XRefStm {target}");
    }
}

#[test]
fn a_hidden_stream_that_is_also_a_section_does_not_cut_the_chain() {
    let (mut file, catalog) = file_with_catalog();
    let old = file.object(PROBE, "(old)");
    let first = file.table(&[catalog, (PROBE, InUse(old))], "");
    let shared = file.xref_stream(6, &[], &format!("/Prev {first}"));
    let startxref = file.table(&[], &format!("/XRefStm {shared} /Prev {shared}"));
    let doc = PdfDocument::from_bytes(file.finish(startxref)).unwrap();
    assert_eq!(read(&doc, PROBE), text("old"));
}

#[test]
fn a_hidden_stream_that_many_sections_name_is_read_once() {
    const SECTIONS: usize = 1_000;
    for (before, step) in [("", 0), (" ", 1), ("0", 1)] {
        let (mut file, catalog) = file_with_catalog();
        file.bytes.extend(before.repeat(SECTIONS).bytes());
        let entries: Vec<_> = (100..50_100).map(|num| (num, Free)).collect();
        let hidden = file.xref_stream(6, &entries, "");
        let mut startxref = file.table(&[catalog], &format!("/XRefStm {hidden}"));
        for i in 0..SECTIONS {
            let target = hidden - step * i;
            startxref = file.table(&[], &format!("/XRefStm {target} /Prev {startxref}"));
        }
        let bytes = file.finish(startxref);
        let doc = within_10s("open", || PdfDocument::from_bytes(bytes).unwrap());
        assert!(doc.xref.get(50_099).is_some(), "{before:?}");
    }
}

#[test]
fn an_xref_stream_section_has_no_hidden_stream() {
    let (mut file, catalog) = file_with_catalog();
    let probe = file.object(PROBE, "(hidden)");
    let hidden = file.xref_stream(6, &[(PROBE, InUse(probe))], "");
    let startxref = file.xref_stream(7, &[catalog], &format!("/Root 1 0 R /XRefStm {hidden}"));
    let doc = PdfDocument::from_bytes(file.finish(startxref)).unwrap();
    assert_eq!(read(&doc, PROBE), PdfObject::Null);
}

#[test]
fn the_keys_of_the_hidden_stream_do_not_reach_the_trailer() {
    let doc = PdfDocument::from_bytes(hidden_page(None)).unwrap();
    let trailer = doc.trailer();
    assert_eq!(trailer.get_ref(b"Root").map(|r| r.obj_num), Some(1));
    for key in [b"Prev".as_slice(), b"Hidden", b"Type", b"W"] {
        assert_eq!(trailer.get(key), None);
    }
}

#[test]
fn an_incremental_save_of_a_hybrid_file_keeps_the_hidden_objects() {
    for listed in [None, Some(Free)] {
        let source = PdfDocument::from_bytes(hidden_page(listed)).unwrap();
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        let added = modifier.add_object(text("added"));
        let saved = incremental_save(&source, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(saved).unwrap();
        assert_eq!(collect_pages(&reopened).unwrap().len(), 1);
        assert!(source.object_refs().any(|r| r.obj_num == PAGE));
        for r in source.object_refs() {
            assert_eq!(
                reopened.resolve(&r).unwrap(),
                source.resolve(&r).unwrap(),
                "{r:?}"
            );
        }
        assert_eq!(reopened.resolve(&added).unwrap(), text("added"));
    }
}

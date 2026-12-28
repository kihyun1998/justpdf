//! Page edits of `DocumentModifier` on nested, damaged and shared page trees (#80).

#[path = "common/pdf.rs"]
mod numbered;

use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::page::{PageInfo, collect_pages};
use justpdf_core::writer::{DocumentModifier, PageBuilder, incremental_save};
use justpdf_core::{IndirectRef, JustPdfError, PdfDict, PdfDocument};

const CATALOG: &str = "<< /Type /Catalog /Pages 2 0 R >>";

fn open(objects: &[(u32, &str)]) -> PdfDocument {
    PdfDocument::from_bytes(numbered::pdf(objects)).unwrap()
}

fn nested() -> PdfDocument {
    open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 20 0 R] /Count 6 >>"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R 12 0 R 13 0 R] /Count 3 \
             /MediaBox [0 0 100 100] /Rotate 90 /Resources << /Font << /A 40 0 R >> >> >>",
        ),
        (11, "<< /Type /Page /Parent 10 0 R >>"),
        (12, "<< /Type /Page /Parent 10 0 R /Rotate 180 >>"),
        (
            13,
            "<< /Type /Page /Parent 10 0 R /Resources << /Font << /C 40 0 R >> >> >>",
        ),
        (
            20,
            "<< /Type /Pages /Parent 2 0 R /Kids [21 0 R 22 0 R 23 0 R] /Count 3 \
             /MediaBox [0 0 200 200] /CropBox [10 10 90 90] /Resources 41 0 R >>",
        ),
        (21, "<< /Type /Page /Parent 20 0 R >>"),
        (22, "<< /Type /Page /Parent 20 0 R >>"),
        (23, "<< /Type /Page /Parent 20 0 R /MediaBox [0 0 50 50] >>"),
        (40, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        (41, "<< /Font << /B 40 0 R >> >>"),
    ])
}

fn dict(doc: &PdfDocument, num: u32) -> Option<PdfDict> {
    let gen_num = doc.object_refs().find(|r| r.obj_num == num)?.gen_num;
    let object = doc.resolve(&IndirectRef {
        obj_num: num,
        gen_num,
    });
    object.ok()?.as_dict().cloned()
}

fn shape(doc: &PdfDocument) -> String {
    fn below(doc: &PdfDocument, num: u32, parent: Option<u32>) -> String {
        let Some(dict) = dict(doc, num) else {
            return format!("{num}(no dict)");
        };
        let found = dict.get_ref(b"Parent").map(|r| r.obj_num);
        let mark = if found == parent {
            ""
        } else {
            "(other parent)"
        };
        if dict.get_name(b"Type") != Some(b"Pages") {
            return format!("{num}{mark}");
        }
        let kids: Vec<String> = dict
            .get_array(b"Kids")
            .unwrap()
            .iter()
            .map(|kid| below(doc, kid.as_reference().unwrap().obj_num, Some(num)))
            .collect();
        let count = dict.get_i64(b"Count").unwrap();
        format!("{num}{mark}:{count}[{}]", kids.join(" "))
    }
    below(doc, 2, None)
}

fn edited(doc: &PdfDocument, edit: impl FnOnce(&mut DocumentModifier)) -> PdfDocument {
    let mut modifier = DocumentModifier::from_document(doc).unwrap();
    edit(&mut modifier);
    PdfDocument::from_bytes(modifier.build().unwrap()).unwrap()
}

fn page_numbers(doc: &PdfDocument) -> Vec<u32> {
    let pages = collect_pages(doc).unwrap();
    pages.iter().map(|page| page.page_ref.obj_num).collect()
}

fn assert_refused(
    doc: &PdfDocument,
    edit: impl FnOnce(&mut DocumentModifier) -> justpdf_core::Result<()>,
) -> JustPdfError {
    let mut modifier = DocumentModifier::from_document(doc).unwrap();
    let before = modifier.writer().objects.clone();
    let error = edit(&mut modifier).unwrap_err();
    assert_eq!(modifier.writer().objects, before);
    error
}

fn assert_out_of_range(error: JustPdfError, expected: (usize, usize)) {
    match error {
        JustPdfError::PageOutOfRange { index, count } => assert_eq!((index, count), expected),
        other => panic!("expected PageOutOfRange, got {other:?}"),
    }
}

#[test]
fn delete_page_takes_one_page_out_of_a_nested_tree() {
    let last = edited(&nested(), |m| m.delete_page(5).unwrap());
    assert_eq!(shape(&last), "2:5[10:3[11 12 13] 20:2[21 22]]");
    assert_eq!(page_numbers(&last), [11, 12, 13, 21, 22]);

    let first = edited(&nested(), |m| m.delete_page(0).unwrap());
    assert_eq!(shape(&first), "2:5[10:2[12 13] 20:3[21 22 23]]");
}

#[test]
fn delete_page_past_the_last_page_is_an_error() {
    let error = assert_refused(&nested(), |m| m.delete_page(6));
    assert_out_of_range(error, (6, 6));
}

#[test]
fn a_node_listed_twice_loses_the_page_in_the_place_named_only() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 10 0 R] /Count 4 >>"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [20 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (
            20,
            "<< /Type /Pages /Parent 10 0 R /Kids [21 0 R 22 0 R] /Count 2 >>",
        ),
        (21, "<< /Type /Page /Parent 20 0 R >>"),
        (22, "<< /Type /Page /Parent 20 0 R >>"),
    ]);
    let doc = edited(&doc, |m| m.delete_page(2).unwrap());
    assert_eq!(page_numbers(&doc), [21, 22, 22]);
    assert_eq!(
        shape(&doc),
        "2:3[10:2[20:2[21 22]] 23:1[24:1[22(other parent)]]]"
    );
}

#[test]
fn a_page_listed_twice_is_deleted_from_the_place_named() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R 3 0 R] /Count 3 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
        (4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
    ]);
    let doc = edited(&doc, |m| m.delete_page(2).unwrap());
    assert_eq!(shape(&doc), "2:2[3 4]");
}

#[test]
fn counts_that_were_wrong_or_missing_are_right_after_an_edit() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 21 0 R] /Count 77 >>"),
        (10, "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R 12 0 R] >>"),
        (11, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
        (12, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
        (21, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
    ]);
    assert_out_of_range(assert_refused(&doc, |m| m.delete_page(3)), (3, 3));
    let doc = edited(&doc, |m| m.delete_page(0).unwrap());
    assert_eq!(shape(&doc), "2:2[10:1[12] 21]");
}

fn damaged() -> PdfDocument {
    open(&[
        (1, CATALOG),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R 9 0 R 4 7 R 6 0 R 5 0 R] /Count 5 \
             /MediaBox [0 0 9 9] /Rotate 90 >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (5, "<< /Type /Page /Parent 2 0 R >>"),
        (6, "[/NotAPage]"),
    ])
}

#[test]
fn a_kid_that_cannot_be_read_counts_as_one_page() {
    assert_out_of_range(assert_refused(&damaged(), |m| m.delete_page(5)), (5, 5));
    let doc = edited(&damaged(), |m| {
        for _ in 0..3 {
            m.delete_page(1).unwrap();
        }
    });
    assert_eq!(shape(&doc), "2:2[3 5]");
}

fn assert_invalid(error: JustPdfError, part: &str) {
    match error {
        JustPdfError::InvalidObject { detail, .. } if detail.contains(part) => {}
        other => panic!("expected InvalidObject with {part:?}, got {other:?}"),
    }
}

#[test]
fn a_kids_array_behind_a_reference_is_refused() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 3 0 R] /Count 2 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
        (10, "<< /Type /Pages /Parent 2 0 R /Kids 12 0 R /Count 1 >>"),
        (11, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
        (12, "[11 0 R]"),
    ]);
    let error = assert_refused(&doc, |m| m.delete_page(0));
    assert_invalid(error, "/Kids of 10 0 R");
}

#[test]
fn a_root_that_is_no_pages_node_is_refused() {
    for root in [
        "<< /Type /Page /MediaBox [0 0 9 9] >>",
        "<< /Kids [3 0 R] /Count 1 >>",
        "[3 0 R]",
    ] {
        let page = (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>");
        let doc = open(&[(1, CATALOG), (2, root), page]);
        let error = assert_refused(&doc, |m| m.delete_page(0));
        assert_invalid(error, "root of the page tree");
    }
}

fn blank() -> PageBuilder {
    PageBuilder::new(300.0, 300.0)
}

#[test]
fn insert_page_goes_before_the_page_at_the_index_in_its_node() {
    for (index, expected) in [
        (0, "2:7[10:4[43 11 12 13] 20:3[21 22 23]]"),
        (3, "2:7[10:3[11 12 13] 20:4[43 21 22 23]]"),
        (6, "2:7[10:3[11 12 13] 20:4[21 22 23 43]]"),
    ] {
        let doc = edited(&nested(), |m| m.insert_page(index, blank()).unwrap());
        assert_eq!(shape(&doc), expected);
    }
}

#[test]
fn insert_page_past_the_end_is_an_error() {
    let error = assert_refused(&nested(), |m| m.insert_page(7, blank()));
    assert_out_of_range(error, (7, 6));
}

#[test]
fn a_page_inserted_into_an_empty_tree_goes_into_the_root() {
    for kids in ["", "/Kids [] /Count 0", "/Kids [10 0 R]"] {
        let root = format!("<< /Type /Pages {kids} >>");
        let doc = open(&[
            (1, CATALOG),
            (2, &root),
            (10, "<< /Type /Pages /Parent 2 0 R /Kids [] /Count 0 >>"),
        ]);
        let error = assert_refused(&doc, |m| m.insert_page(1, blank()));
        assert_out_of_range(error, (1, 0));
        let doc = edited(&doc, |m| m.insert_page(0, blank()).unwrap());
        assert_eq!(page_numbers(&doc), [12], "{kids}");
        assert!(shape(&doc).starts_with("2:1[12"), "{kids}");
    }
}

#[test]
fn a_page_inserted_into_a_node_listed_twice_is_in_one_place() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 10 0 R] /Count 2 >>"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R] /Count 1 >>",
        ),
        (11, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
    ]);
    let doc = edited(&doc, |m| m.insert_page(2, blank()).unwrap());
    assert_eq!(shape(&doc), "2:3[10:1[11] 12:2[11(other parent) 14]]");
}

#[test]
fn an_inserted_page_looks_as_it_was_built() {
    for (above, node) in [
        ("/Rotate 90 /CropBox [0 0 10 10]", ""),
        ("", "/Rotate 6 0 R /CropBox 7 0 R"),
        ("", "/CropBox [0 0 8 0 R 10]"),
    ] {
        let root = format!("<< /Type /Pages /Kids [10 0 R] /Count 1 {above} >>");
        let node = format!("<< /Type /Pages /Parent 2 0 R /Kids [11 0 R] /Count 1 {node} >>");
        let doc = open(&[
            (1, CATALOG),
            (2, &root),
            (6, "90"),
            (7, "[0 0 10 10]"),
            (8, "10"),
            (10, &node),
            (11, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
        ]);
        let doc = edited(&doc, |m| m.insert_page(1, blank()).unwrap());
        let page = dict(&doc, 13).unwrap();
        assert_eq!(page.get(b"CropBox"), page.get(b"MediaBox"), "{node}");
        let turned = above.contains("Rotate") || node.contains("Rotate");
        assert_eq!(page.get_i64(b"Rotate"), turned.then_some(0), "{node}");
    }
}

#[test]
fn a_page_inserted_where_nothing_is_inherited_gets_no_entries() {
    let doc = open(&[(1, CATALOG), (2, "<< /Type /Pages /Kids [] /Count 0 >>")]);
    let doc = edited(&doc, |m| m.insert_page(0, blank()).unwrap());
    let page = dict(&doc, 4).unwrap();
    assert!(page.get(b"Rotate").is_none() && page.get(b"CropBox").is_none());
}

fn looks(doc: &PdfDocument) -> Vec<String> {
    let look = |page: PageInfo| {
        let resources = page.resources_ref.map(|r| match &*r {
            justpdf_core::PdfObject::Reference(r) => doc.resolve(r).unwrap(),
            direct => direct.clone(),
        });
        let boxes = (page.media_box, page.crop_box);
        format!("{boxes:?} {} {resources:?}", page.rotate)
    };
    collect_pages(doc).unwrap().into_iter().map(look).collect()
}

#[test]
fn reorder_pages_puts_the_pages_under_the_root_and_keeps_their_look() {
    let doc = edited(&nested(), |m| m.reorder_pages(&[5, 4, 3, 2, 1, 0]).unwrap());
    assert_eq!(shape(&doc), "2:6[23 22 21 13 12 11]");
    let mut before = looks(&nested());
    before.reverse();
    assert_eq!(looks(&doc), before);
}

#[test]
fn an_order_that_is_no_permutation_is_an_error() {
    let refused = |order: &[usize]| assert_refused(&nested(), |m| m.reorder_pages(order));
    assert_out_of_range(refused(&[0, 1, 2, 3, 4, 6]), (6, 6));
    assert_invalid(refused(&[0, 1, 2, 3, 4, 4]), "page index 4 twice");
    assert_invalid(refused(&[0, 1, 2, 3, 4, 5, 0]), "page index 0 twice");
    assert_invalid(refused(&[0, 1, 2, 4, 5]), "page index 3");
}

#[test]
fn inherited_resources_are_written_once() {
    let mut modifier = DocumentModifier::from_document(&nested()).unwrap();
    let before = modifier.writer().objects.len();
    modifier.reorder_pages(&[0, 1, 2, 3, 4, 5]).unwrap();
    assert_eq!(modifier.writer().objects.len(), before + 1);

    let doc = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
    let resources = [11, 12, 13, 21].map(|num| {
        let page = dict(&doc, num).unwrap();
        page.get_ref(b"Resources").map(|r| r.obj_num)
    });
    assert_eq!(resources, [Some(42), Some(42), None, Some(41)]);
}

#[test]
fn boxes_behind_references_are_pushed_down_as_values() {
    let doc = open(&[
        (1, CATALOG),
        (
            2,
            "<< /Type /Pages /Kids [10 0 R] /Count 3 /MediaBox [0 0 5 5] /Rotate 7 0 R >>",
        ),
        (6, "[0 0 60 60]"),
        (7, "90"),
        (8, "80"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R 12 0 R 13 0 R] /Count 3 /MediaBox 6 0 R >>",
        ),
        (11, "<< /Type /Page /Parent 10 0 R >>"),
        (
            12,
            "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 8 0 R 80] >>",
        ),
        (
            13,
            "<< /Type /Page /Parent 10 0 R /MediaBox [0 0] /Rotate 0 >>",
        ),
    ]);
    let doc = edited(&doc, |m| m.reorder_pages(&[0, 1, 2]).unwrap());
    let pages = collect_pages(&doc).unwrap();
    let sizes: Vec<_> = pages.iter().map(|p| (p.media_box.urx, p.rotate)).collect();
    assert_eq!(sizes, [(60.0, 90), (80.0, 90), (60.0, 0)]);
}

#[test]
fn select_pages_keeps_the_pages_named_in_the_order_given() {
    let doc = edited(&nested(), |m| m.select_pages(&[4, 0]).unwrap());
    assert_eq!(shape(&doc), "2:2[22 11]");
    let before = looks(&nested());
    assert_eq!(looks(&doc), [before[4].clone(), before[0].clone()]);
}

#[test]
fn select_pages_refuses_no_page_and_a_page_that_is_not_there() {
    assert_invalid(
        assert_refused(&nested(), |m| m.select_pages(&[])),
        "no page",
    );
    let error = assert_refused(&nested(), |m| m.select_pages(&[0, 6]));
    assert_out_of_range(error, (6, 6));
}

#[test]
fn select_pages_removes_a_page_a_bookmark_still_names() {
    let doc = open(&[
        (1, "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>"),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
        (
            4,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 7 0 R >>",
        ),
        (5, "<< /Type /Outlines /First 6 0 R /Last 6 0 R /Count 1 >>"),
        (6, "<< /Title (second) /Parent 5 0 R /Dest [4 0 R /Fit] >>"),
        (7, "<< /Length 1 >>\nstream\nn\nendstream"),
    ]);
    let doc = edited(&doc, |m| {
        m.select_pages(&[0]).unwrap();
        m.garbage_collect();
    });
    let mut left: Vec<u32> = doc.object_refs().map(|r| r.obj_num).collect();
    left.sort();
    assert_eq!(left, [1, 2, 3, 5, 6]);
}

#[test]
fn a_page_selected_twice_is_two_page_objects() {
    let doc = edited(&nested(), |m| m.select_pages(&[0, 0]).unwrap());
    assert_eq!(shape(&doc), "2:2[11 43]");
    let first = looks(&nested())[0].clone();
    assert_eq!(looks(&doc), [first.clone(), first]);
}

#[test]
fn a_page_in_two_places_keeps_what_it_inherits_in_each() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 20 0 R] /Count 2 >>"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
        ),
        (11, "<< /Type /Page /Parent 10 0 R >>"),
        (
            20,
            "<< /Type /Pages /Parent 2 0 R /Kids [11 0 R] /Count 1 /MediaBox [0 0 200 200] >>",
        ),
    ]);
    let before = looks(&doc);
    let doc = edited(&doc, |m| m.reorder_pages(&[1, 0]).unwrap());
    assert_eq!(shape(&doc), "2:2[11 21]");
    assert_eq!(looks(&doc), [before[1].clone(), before[0].clone()]);
}

#[test]
fn the_root_keeps_what_a_page_that_cannot_be_read_may_inherit() {
    let readable = edited(&damaged(), |m| m.select_pages(&[4]).unwrap());
    assert_eq!(shape(&readable), "2:1[5]");
    assert_eq!(collect_pages(&readable).unwrap()[0].rotate, 90);
    let root = dict(&readable, 2).unwrap();
    assert!(root.get(b"MediaBox").is_none() && root.get(b"Rotate").is_none());
    assert!(dict(&readable, 4).is_some());

    let unreadable = edited(&damaged(), |m| m.reorder_pages(&[4, 1, 2, 3, 0]).unwrap());
    let root = dict(&unreadable, 2).unwrap();
    assert_eq!(root.get_i64(b"Count"), Some(5));
    let kids = root.get_array(b"Kids").unwrap().iter();
    let kids: Vec<u32> = kids.map(|k| k.as_reference().unwrap().obj_num).collect();
    assert_eq!(kids, [5, 9, 4, 6, 3]);
    assert!(root.get(b"MediaBox").is_some() && root.get(b"Rotate").is_some());
}

#[test]
fn select_pages_does_not_remove_a_catalog_listed_as_a_page() {
    let doc = open(&[
        (1, CATALOG),
        (
            2,
            "<< /Type /Pages /Kids [1 0 R 3 0 R] /Count 2 /MediaBox [0 0 9 9] >>",
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>"),
    ]);
    let doc = edited(&doc, |m| m.select_pages(&[1]).unwrap());
    assert_eq!(page_numbers(&doc), [3]);
}

#[test]
fn an_incremental_save_after_select_pages_has_the_pages_selected() {
    let source = nested();
    let mut modifier = DocumentModifier::from_document(&source).unwrap();
    modifier.select_pages(&[4, 0]).unwrap();
    let saved = incremental_save(&source, modifier).unwrap();
    let doc = PdfDocument::from_bytes(saved).unwrap();
    assert_eq!(shape(&doc), "2:2[22 11]");
    assert!(dict(&doc, 12).is_none());
}

type Edit = fn(&mut DocumentModifier) -> justpdf_core::Result<()>;

const EDITS: [Edit; 4] = [
    |m| m.delete_page(0),
    |m| m.insert_page(0, blank()),
    |m| m.reorder_pages(&[1, 0]),
    |m| m.select_pages(&[0]),
];

#[test]
fn a_tree_with_an_unreadable_kid_and_another_root_count_is_refused() {
    for (count, refused) in [
        ("/Count 2", false),
        ("/Count 2.0", false),
        ("/Count 7 0 R", false),
        ("/Count 3", true),
        ("/Count -2", true),
        ("/Count /Two", true),
        ("", true),
    ] {
        let root = format!("<< /Type /Pages /Kids [10 0 R 3 0 R] {count} >>");
        let doc = open(&[
            (1, CATALOG),
            (2, &root),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
            (7, "2"),
        ]);
        for (number, edit) in EDITS.into_iter().enumerate() {
            if refused {
                assert_invalid(assert_refused(&doc, edit), "10 0 R cannot be read");
            } else if number != 3 {
                edited(&doc, |m| edit(m).unwrap());
            }
        }
    }
}

#[test]
fn a_wrong_root_count_over_readable_kids_is_no_reason_to_refuse() {
    for count in ["/Count 3", ""] {
        let root = format!("<< /Type /Pages /Kids [3 0 R 4 0 R] /MediaBox [0 0 9 9] {count} >>");
        let doc = open(&[
            (1, CATALOG),
            (2, &root),
            (3, "<< /Type /Page /Parent 2 0 R >>"),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
        ]);
        for edit in EDITS {
            edited(&doc, |m| edit(m).unwrap());
        }
    }
}

#[test]
fn select_pages_refuses_a_page_that_cannot_be_read() {
    for index in [1, 2, 3] {
        let error = assert_refused(&damaged(), |m| m.select_pages(&[0, index]));
        assert_invalid(error, &format!("page index {index} "));
    }
}

#[test]
fn a_dictionary_written_directly_in_kids_is_refused_where_the_tree_is_rebuilt() {
    let doc = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [10 0 R 5 0 R] /Count 3 >>"),
        (3, "<< /Type /Page /Parent 10 0 R /MediaBox [0 0 9 9] >>"),
        (5, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
        (
            10,
            "<< /Type /Pages /Parent 2 0 R /Count 2 \
             /Kids [3 0 R null << /Type /Page /MediaBox [0 0 8 8] >>] >>",
        ),
    ]);
    for edit in [EDITS[2], EDITS[3]] {
        assert_invalid(assert_refused(&doc, edit), "/Kids of 10 0 R");
    }
    let deleted = edited(&doc, |m| m.delete_page(0).unwrap());
    let kids = dict(&deleted, 10).unwrap();
    assert_eq!(kids.get_array(b"Kids").unwrap().len(), 2);

    let with_null = open(&[
        (1, CATALOG),
        (2, "<< /Type /Pages /Kids [null 3 0 R 5 0 R] /Count 2 >>"),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
        (5, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>"),
    ]);
    let doc = edited(&with_null, |m| m.reorder_pages(&[1, 0]).unwrap());
    assert_eq!(shape(&doc), "2:2[5 3]");
}

#[test]
fn page_edits_after_packing_are_refused() {
    for edit in EDITS {
        let mut modifier = DocumentModifier::from_document(&nested()).unwrap();
        modifier.pack_object_streams(100).unwrap();
        let before = modifier.writer().objects.clone();
        assert_invalid(edit(&mut modifier).unwrap_err(), "pack_object_streams");
        assert_eq!(modifier.writer().objects, before);
    }
}

fn with_secret(root: &str) -> PdfDocument {
    open(&[
        (1, CATALOG),
        (2, root),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [7 0 R] >>",
        ),
        (4, "<< /Type /Page /Parent 2 0 R >>"),
        (5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        (
            6,
            "<< /Length 40 >>\nstream\nBT /F1 12 Tf 20 50 Td (Secret) Tj ET     \nendstream",
        ),
        (7, "<< /Type /Annot /Subtype /Redact /Rect [0 0 300 300] >>"),
    ])
}

fn two_pages_with_secret() -> PdfDocument {
    with_secret(
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 300 300] \
         /Rotate 90 /Resources << /Font << /F1 5 0 R >> >> >>",
    )
}

fn holds_secret(modifier: DocumentModifier) -> bool {
    let bytes = modifier.build().unwrap();
    bytes.windows(6).any(|window| window == b"Secret")
}

#[test]
fn redaction_after_a_page_edit_keeps_what_the_page_inherited() {
    let source = two_pages_with_secret();
    let look = looks(&source)[0].clone();
    for (edit, at) in [(EDITS[2], 1), (EDITS[3], 0)] {
        let doc = edited(&source, |m| {
            edit(m).unwrap();
            apply_redactions(m, &source, 0).unwrap();
        });
        assert_eq!(looks(&doc)[at], look);
        assert!(dict(&doc, 3).unwrap().get(b"Annots").is_none());
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        edit(&mut modifier).unwrap();
        apply_redactions(&mut modifier, &source, 0).unwrap();
        assert!(!holds_secret(modifier));
    }
}

#[test]
fn redaction_of_a_page_that_was_left_out_removes_its_content_and_does_not_restore_it() {
    let source = two_pages_with_secret();
    let mut modifier = DocumentModifier::from_document(&source).unwrap();
    modifier.select_pages(&[1]).unwrap();
    apply_redactions(&mut modifier, &source, 0).unwrap();
    assert!(modifier.find_object_pub(3).is_none());
    assert!(!holds_secret(modifier));
}

#[test]
fn redaction_is_refused_after_an_edit_that_gave_a_page_a_second_object() {
    let twice = with_secret("<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 /MediaBox [0 0 9 9] >>");
    let select: Edit = |m| m.select_pages(&[0, 0]);
    for (source, edit) in [
        (&twice, EDITS[2]),
        (&twice, select),
        (&two_pages_with_secret(), select),
    ] {
        let mut modifier = DocumentModifier::from_document(source).unwrap();
        edit(&mut modifier).unwrap();
        modifier.select_pages(&[1]).unwrap();
        let before = modifier.writer().objects.clone();
        match apply_redactions(&mut modifier, source, 0) {
            Err(JustPdfError::AnnotationError { detail }) => {
                assert!(detail.contains("before"), "{detail}")
            }
            other => panic!("expected AnnotationError, got {other:?}"),
        }
        assert_eq!(modifier.writer().objects, before);

        let mut modifier = DocumentModifier::from_document(source).unwrap();
        apply_redactions(&mut modifier, source, 0).unwrap();
        edit(&mut modifier).unwrap();
        assert!(!holds_secret(modifier));
    }
}

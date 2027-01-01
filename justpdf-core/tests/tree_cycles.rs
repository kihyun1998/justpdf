//! Tree walkers against cyclic, shared-node (#52) and deeply nested trees (#122).

#[path = "common/pdf.rs"]
mod numbered;
#[path = "common/timeout.rs"]
mod timeout;

use justpdf_core::color::ColorSpace;
use justpdf_core::embedded_file::{add_embedded_file, extract_file, read_embedded_files};
use justpdf_core::form::parse_acroform;
use justpdf_core::outline::{has_outlines, read_named_destinations, read_outlines};
use justpdf_core::page::{collect_pages, find_page, get_page, page_count};
use justpdf_core::page_label::read_page_labels;
use justpdf_core::sign::detect_signatures;
use justpdf_core::writer::{CompressOptions, DocumentModifier, compress_pdf, merge_documents};
use justpdf_core::{IndirectRef, JustPdfError, PdfDocument, PdfObject};

/// Builds a PDF whose object `n` (1-based) is `objects[n - 1]`, with a
/// correct xref table and `/Root 1 0 R`.
fn pdf(objects: &[&str]) -> PdfDocument {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref_at = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    PdfDocument::from_bytes(out).unwrap()
}

fn assert_cycle<T: std::fmt::Debug>(result: justpdf_core::Result<T>, obj_num: u32) {
    match result {
        Err(JustPdfError::CircularReference {
            obj_num: n,
            gen_num: 0,
        }) => assert_eq!(n, obj_num),
        other => panic!("expected CircularReference at {obj_num}, got {other:?}"),
    }
}

// ---- page tree: a cycle is an error --------------------------------------

/// Pages node 3 lists its own parent 2 as a kid.
fn cyclic_page_tree() -> PdfDocument {
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 5 >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 2 0 R] /Count 5 >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
    ])
}

#[test]
fn collect_pages_rejects_page_tree_cycle() {
    assert_cycle(collect_pages(&cyclic_page_tree()), 2);
}

#[test]
fn get_page_rejects_page_tree_cycle() {
    assert_cycle(get_page(&cyclic_page_tree(), 3), 2);
}

/// `/Pages` lists itself as its only kid: a cycle, not an index past the
/// last page (#134).
#[test]
fn get_page_rejects_pages_node_listing_itself() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [2 0 R] /Count 1 >>",
    ]);
    assert_cycle(get_page(&doc, 0), 2);
}

#[test]
fn page_edits_reject_page_tree_cycle() {
    assert_cycle(SELECT_FIRST_PAGE(&cyclic_page_tree()), 2);
}

#[test]
fn page_tree_shared_kid_is_not_a_cycle() {
    // Intermediate node 3 is listed twice under the same parent.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count 2 >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
    ]);
    assert_eq!(collect_pages(&doc).unwrap().len(), 2);
    assert_eq!(get_page(&doc, 1).unwrap().page_ref.obj_num, 4);
    assert_eq!(SELECT_FIRST_PAGE(&doc).unwrap(), 1);
}

#[test]
fn compression_looks_for_inherited_resources_past_a_parent_cycle_once() {
    let content = format!("{}{} pop", "[".repeat(65), "]".repeat(65));
    let bytes = numbered::pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            "<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 >>".to_string(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R >>".to_string(),
        ),
        (
            4,
            format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ),
        ),
    ]);
    let compressed = timeout::within_10s("compress_pdf", move || {
        compress_pdf(&bytes, &CompressOptions::preset_high()).is_ok()
    });
    assert!(compressed);
}

// ---- field trees: a cycle is an error ------------------------------------

/// Field 4 lists its parent 3 as a kid.
fn cyclic_field_tree() -> PdfDocument {
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R] >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /T (a) /FT /Sig /Kids [4 0 R] >>",
        "<< /T (b) /Parent 3 0 R /Kids [3 0 R] >>",
    ])
}

#[test]
fn parse_acroform_rejects_field_tree_cycle() {
    assert_cycle(parse_acroform(&cyclic_field_tree()), 3);
}

#[test]
fn detect_signatures_rejects_field_tree_cycle() {
    assert_cycle(detect_signatures(&cyclic_field_tree()), 3);
}

#[test]
fn field_tree_shared_kid_is_not_a_cycle() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R] >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /T (a) /FT /Tx /Kids [4 0 R 4 0 R] >>",
        "<< /T (b) /Parent 3 0 R /Kids [5 0 R] >>",
        "<< /T (c) /Parent 4 0 R >>",
    ]);
    assert_eq!(parse_acroform(&doc).unwrap().unwrap().fields.len(), 2);
    assert!(detect_signatures(&doc).unwrap().is_empty());
}

// ---- outlines: a cycle is an error ---------------------------------------

#[test]
fn read_outlines_rejects_child_pointing_at_ancestor() {
    // Item 5 (child of 4) has item 4 as its own first child.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Type /Outlines /First 4 0 R >>",
        "<< /Title (a) /Parent 3 0 R /First 5 0 R >>",
        "<< /Title (b) /Parent 4 0 R /First 4 0 R >>",
    ]);
    assert_cycle(read_outlines(&doc), 4);
}

#[test]
fn has_outlines_asks_only_for_a_first_item() {
    for (outlines, expected) in [
        ("", false),
        ("/Outlines << >>", false),
        ("/Outlines << /First 9 0 R >>", false),
        ("/Outlines << /First 4 0 R >>", true),
        ("/Outlines 3 0 R", true),
    ] {
        let doc = pdf(&[
            &format!("<< /Type /Catalog /Pages 2 0 R {outlines} >>"),
            "<< /Type /Pages /Kids [] /Count 0 >>",
            "<< /Type /Outlines /First 4 0 R /Last 4 0 R >>",
            "<< /Title (A) /Parent 3 0 R /First 4 0 R /Last 4 0 R >>",
        ]);
        assert_eq!(has_outlines(&doc).unwrap(), expected, "{outlines}");
    }
}

#[test]
fn read_outlines_rejects_next_pointing_at_ancestor() {
    // Item 5 (child of 4) names item 4 as its next sibling.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Type /Outlines /First 4 0 R >>",
        "<< /Title (a) /Parent 3 0 R /First 5 0 R >>",
        "<< /Title (b) /Parent 4 0 R /Next 4 0 R >>",
    ]);
    assert_cycle(read_outlines(&doc), 4);
}

#[test]
fn read_outlines_sibling_loop_still_stops_quietly() {
    // Items 4 and 5 name each other as next; no ancestor is involved.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Type /Outlines /First 4 0 R >>",
        "<< /Title (a) /Parent 3 0 R /Next 5 0 R >>",
        "<< /Title (b) /Parent 3 0 R /Next 4 0 R >>",
    ]);
    let titles: Vec<_> = read_outlines(&doc)
        .unwrap()
        .into_iter()
        .map(|i| i.title)
        .collect();
    assert_eq!(titles, ["a", "b"]);
}

// ---- number and name trees: a cyclic branch is skipped -------------------

#[test]
fn read_page_labels_skips_cyclic_kid() {
    // Node 4 lists the root 3 as a kid, next to leaf 5. The root has an
    // entry of its own.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Nums [0 << /S /r >>] /Kids [4 0 R] >>",
        "<< /Kids [3 0 R 5 0 R] >>",
        "<< /Nums [2 << /S /D >>] >>",
    ]);
    let starts: Vec<_> = read_page_labels(&doc)
        .unwrap()
        .iter()
        .map(|r| r.start_page)
        .collect();
    assert_eq!(starts, [0, 2]);
}

#[test]
fn read_page_labels_keeps_shared_kid() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Kids [4 0 R 4 0 R] >>",
        "<< /Nums [0 << /S /D >>] >>",
    ]);
    assert_eq!(read_page_labels(&doc).unwrap().len(), 2);
}

#[test]
fn read_embedded_files_skips_cyclic_kid() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Names [(a.txt) << /Type /Filespec /F (a.txt) >>] /Kids [4 0 R] >>",
        "<< /Kids [3 0 R 5 0 R] >>",
        "<< /Names [(b.txt) << /Type /Filespec /F (b.txt) >>] >>",
    ]);
    let names: Vec<_> = read_embedded_files(&doc)
        .unwrap()
        .into_iter()
        .map(|f| f.filename)
        .collect();
    assert_eq!(names, ["a.txt", "b.txt"]);
}

#[test]
fn read_embedded_files_keeps_shared_kid() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Kids [4 0 R 4 0 R] >>",
        "<< /Names [(a.txt) << /Type /Filespec /F (a.txt) >>] >>",
    ]);
    assert_eq!(read_embedded_files(&doc).unwrap().len(), 2);
}

#[test]
fn read_embedded_files_follows_an_indirect_array() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Kids 4 0 R >>",
        "[5 0 R]",
        "<< /Names 6 0 R >>",
        "[(a.txt) << /Type /Filespec /F (a.txt) >>]",
    ]);
    assert_eq!(read_embedded_files(&doc).unwrap().len(), 1);
}

#[test]
fn read_named_destinations_keeps_shared_kid() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names 6 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Kids [4 0 R 4 0 R] >>",
        "<< /Names [(leaf) [5 0 R /Fit]] >>",
        "<< /Type /Page >>",
        "<< /Dests 3 0 R >>",
    ]);
    assert_eq!(read_named_destinations(&doc).unwrap().len(), 2);
}

#[test]
fn read_named_destinations_skips_cyclic_kid() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names 6 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Names [(root) [7 0 R /Fit]] /Kids [4 0 R] >>",
        "<< /Kids [3 0 R 5 0 R] >>",
        "<< /Names [(leaf) [7 0 R /Fit]] >>",
        "<< /Dests 3 0 R >>",
        "<< /Type /Page >>",
    ]);
    let names: Vec<_> = read_named_destinations(&doc)
        .unwrap()
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["root", "leaf"]);
}

#[test]
fn read_named_destinations_skips_cyclic_kid_on_every_path() {
    // Catalog /Names and its /Dests, each inline or indirect. Node 4 lists
    // node 3 (the root when /Dests is indirect) as a kid next to leaf 5.
    let cases: [(&str, &str, &[&str]); 3] = [
        (
            "inline /Names, indirect /Dests",
            "<< /Dests 3 0 R >>",
            &["root", "leaf"],
        ),
        (
            "inline /Names, inline /Dests",
            "<< /Dests << /Names [(top) [7 0 R /Fit]] /Kids [3 0 R] >> >>",
            &["top", "root", "leaf"],
        ),
        (
            "indirect /Names, inline /Dests",
            "6 0 R",
            &["top", "root", "leaf"],
        ),
    ];
    for (layout, names, expected) in cases {
        let catalog = format!("<< /Type /Catalog /Pages 2 0 R /Names {names} >>");
        let doc = pdf(&[
            &catalog,
            "<< /Type /Pages /Kids [] /Count 0 >>",
            "<< /Names [(root) [7 0 R /Fit]] /Kids [4 0 R] >>",
            "<< /Kids [3 0 R 5 0 R] >>",
            "<< /Names [(leaf) [7 0 R /Fit]] >>",
            "<< /Dests << /Names [(top) [7 0 R /Fit]] /Kids [3 0 R] >> >>",
            "<< /Type /Page >>",
        ]);
        let names: Vec<_> = read_named_destinations(&doc)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, expected, "{layout}");
    }
}

// ---- shared nodes: a walk past its visit budget (#120) -------------------

/// `k` intermediate nodes, one under the other. `node(i, next)` is intermediate
/// node `i`, whose object number is `first + i`; `bottom` is the node under the
/// last one.
fn chain(
    prefix: &[&str],
    k: usize,
    node: impl Fn(usize, usize) -> String,
    bottom: &str,
) -> PdfDocument {
    let first = prefix.len() + 1;
    let mut objects: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
    objects.extend((0..k).map(|i| node(i, first + i + 1)));
    objects.push(bottom.to_string());
    pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>())
}

fn assert_limit<T>(result: justpdf_core::Result<T>) {
    match result {
        Err(JustPdfError::LimitExceeded { .. }) => {}
        other => panic!("expected LimitExceeded, got {:?}", other.map(|_| ())),
    }
}

/// Every node lists the next one twice, so a walk that reads every listing
/// visits the bottom node 2^16 times.
fn doubling_page_tree(count: &str) -> PdfDocument {
    doubling_page_tree_with(|_| format!("/Count {count}"))
}

fn doubling_page_tree_with(count_at_level: impl Fn(usize) -> String) -> PdfDocument {
    chain(
        &["<< /Type /Catalog /Pages 2 0 R >>"],
        16,
        |level, next| {
            let count = count_at_level(level);
            format!("<< /Type /Pages /Kids [{next} 0 R {next} 0 R] {count} >>")
        },
        "<< /Type /Page /MediaBox [0 0 100 100] >>",
    )
}

fn honest_count(level: usize) -> String {
    format!("/Count {}", 1 << (16 - level))
}

#[test]
fn an_honest_count_over_shared_nodes_serves_pages_collect_pages_refuses() {
    let doc = doubling_page_tree_with(honest_count);
    assert_eq!(page_count(&doc).unwrap(), 65536);
    assert_eq!(get_page(&doc, 65535).unwrap().index, 65535);
    assert_limit(collect_pages(&doc));
}

#[test]
fn page_count_stops_at_visit_limit_without_a_root_count() {
    let doc = doubling_page_tree_with(|level| match level {
        0 => String::new(),
        _ => honest_count(level),
    });
    assert_limit(page_count(&doc));
}

#[test]
fn collect_pages_stops_at_visit_limit() {
    assert_limit(collect_pages(&doubling_page_tree("65536")));
}

#[test]
fn page_edits_stop_at_visit_limit() {
    assert_limit(SELECT_FIRST_PAGE(&doubling_page_tree("65536")));
}

#[test]
fn collect_pages_reads_a_large_unshared_tree() {
    // 100 intermediate nodes of 50 distinct pages each.
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        String::new(),
    ];
    let mut kids = Vec::new();
    for _ in 0..100 {
        let node = objects.len() + 1;
        kids.push(format!("{node} 0 R"));
        let leaves: Vec<String> = (1..=50).map(|j| format!("{} 0 R", node + j)).collect();
        objects.push(format!(
            "<< /Type /Pages /Kids [{}] /Count 50 >>",
            leaves.join(" ")
        ));
        objects.extend((0..50).map(|_| "<< /Type /Page /MediaBox [0 0 100 100] >>".to_string()));
    }
    objects[1] = format!("<< /Type /Pages /Kids [{}] /Count 5000 >>", kids.join(" "));
    let doc = pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(collect_pages(&doc).unwrap().len(), 5000);
    assert_eq!(get_page(&doc, 4999).unwrap().page_ref.obj_num, 5102);
}

#[test]
fn get_page_stops_at_visit_limit_when_count_lies() {
    // Every /Count claims more pages than the tree reaches, so no subtree is
    // skipped and the walk goes through every listing.
    assert_limit(get_page(&doubling_page_tree("999999999"), 999_999_998));
}

#[test]
fn get_page_walks_through_negative_count() {
    // Four leaves through a shared node; the negative /Count says nothing.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 3 0 R] /Count -1 >>",
        "<< /Type /Pages /Kids [4 0 R 4 0 R] /Count -1 >>",
        "<< /Type /Page /MediaBox [0 0 100 100] >>",
    ]);
    assert_eq!(get_page(&doc, 2).unwrap().index, 2);
    assert!(get_page(&doc, 4).is_err());
}

#[test]
fn get_page_walks_through_missing_count() {
    // Node 3 has no /Count; collect_pages finds its two pages.
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 2 >>",
        "<< /Type /Pages /Kids [4 0 R 5 0 R] >>",
        "<< /Type /Page /MediaBox [0 0 100 100] >>",
        "<< /Type /Page /MediaBox [0 0 100 100] >>",
    ]);
    assert_eq!(collect_pages(&doc).unwrap()[1].page_ref.obj_num, 5);
    assert_eq!(get_page(&doc, 1).unwrap().page_ref.obj_num, 5);
}

#[test]
fn page_count_counts_the_nodes_collect_pages_collects() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 5 0 R 6 0 R << /Type /Page >>] >>",
        "<< /Type /Pages /Kids [4 0 R] /MediaBox [0 0 100 100] >>",
        "<< /Contents [] >>",
        "<< /MediaBox [0 0 100 100] >>",
        "<< /Contents [] >>",
    ]);
    assert_eq!(collect_pages(&doc).unwrap().len(), 2);
    assert_eq!(page_count(&doc).unwrap(), 2);
}

#[test]
fn page_count_rejects_page_tree_cycle_without_a_root_count() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 2 0 R] /Count 5 >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
    ]);
    assert_cycle(page_count(&doc), 2);
}

#[test]
fn a_page_s_own_media_box_replaces_the_inherited_one() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 50 50] >>",
    ]);
    assert_eq!(collect_pages(&doc).unwrap()[0].media_box.width(), 50.0);
    assert_eq!(get_page(&doc, 0).unwrap().media_box.width(), 50.0);
}

#[test]
fn page_count_counts_the_tree_without_a_usable_root_count() {
    for count in ["", "/Count /Foo", "/Count -1", "/Count 4 0 R"] {
        let doc = pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>",
            &format!("<< /Type /Pages /Kids [3 0 R] {count} >>"),
            "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R 6 0 R] >>",
            "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
            "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
        ]);
        assert_eq!(page_count(&doc).unwrap(), 3, "{count:?}");
        assert_eq!(get_page(&doc, 2).unwrap().page_ref.obj_num, 6, "{count:?}");
    }
}

#[test]
fn find_page_numbers_pages_as_collect_pages_does_under_a_false_count() {
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>",
        "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
        "<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
    ]);
    let found = [0, 1, 2].map(|index| find_page(&doc, index).unwrap().page_ref.obj_num);
    assert_eq!(found, [4, 5, 6]);
    assert_eq!(get_page(&doc, 1).unwrap().page_ref.obj_num, 6);
}

#[test]
fn find_page_answers_as_get_page_where_collect_pages_gives_no_page() {
    let shared = doubling_page_tree_with(honest_count);
    assert_eq!(find_page(&shared, 65535).unwrap().index, 65535);

    let cyclic = cyclic_page_tree();
    assert_eq!(find_page(&cyclic, 0).unwrap().page_ref.obj_num, 4);
    assert_cycle(find_page(&cyclic, 3), 2);

    let overstated = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
    ]);
    let below_count = find_page(&overstated, 1);
    assert!(
        matches!(below_count, Err(JustPdfError::InvalidObject { .. })),
        "{below_count:?}"
    );
    let at_count = find_page(&overstated, 2);
    assert!(
        matches!(
            at_count,
            Err(JustPdfError::PageOutOfRange { index: 2, count: 2 })
        ),
        "{at_count:?}"
    );
}

fn doubling_field_tree(ft: &str) -> PdfDocument {
    chain(
        &[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R] >> >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        16,
        |i, next| format!("<< /T (f{i}) /FT /{ft} /Kids [{next} 0 R {next} 0 R] >>"),
        "<< /T (leaf) >>",
    )
}

#[test]
fn parse_acroform_stops_at_visit_limit() {
    assert_limit(parse_acroform(&doubling_field_tree("Tx")));
}

#[test]
fn detect_signatures_stops_at_visit_limit() {
    assert_limit(detect_signatures(&doubling_field_tree("Sig")));
}

#[test]
fn read_outlines_stops_at_visit_limit() {
    // On each level, item a and its next sibling b share a's first child, so
    // every level doubles the items read below it.
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>".to_string(),
        "<< /Type /Pages /Kids [] /Count 0 >>".to_string(),
        "<< /Type /Outlines /First 4 0 R >>".to_string(),
    ];
    for i in 0..16 {
        let a = 4 + 2 * i;
        objects.push(format!(
            "<< /Title (a{i}) /Next {} 0 R /First {} 0 R >>",
            a + 1,
            a + 2
        ));
        objects.push(format!("<< /Title (b{i}) /First {} 0 R >>", a + 2));
    }
    objects.push("<< /Title (leaf) >>".to_string());
    let doc = pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>());
    assert_limit(read_outlines(&doc));
}

/// A lookup tree past its visit budget skips the rest of its listings and
/// returns some entries, far fewer than the 2^16 listings.
fn assert_truncated(len: usize) {
    assert!(
        (1..100).contains(&len),
        "expected a truncated result, got {len} entries"
    );
}

#[test]
fn read_page_labels_stops_at_visit_limit() {
    let doc = chain(
        &[
            "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        16,
        |_, next| format!("<< /Kids [{next} 0 R {next} 0 R] >>"),
        "<< /Nums [0 << /S /D >>] >>",
    );
    assert_truncated(read_page_labels(&doc).unwrap().len());
}

#[test]
fn read_embedded_files_stops_at_visit_limit() {
    let doc = chain(
        &[
            "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        16,
        |_, next| format!("<< /Kids [{next} 0 R {next} 0 R] >>"),
        "<< /Names [(a.txt) << /Type /Filespec /F (a.txt) >>] >>",
    );
    assert_truncated(read_embedded_files(&doc).unwrap().len());
}

#[test]
fn read_named_destinations_stops_at_visit_limit() {
    let doc = chain(
        &[
            "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 4 0 R >> >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
            "<< /Type /Page >>",
        ],
        16,
        |_, next| format!("<< /Kids [{next} 0 R {next} 0 R] >>"),
        "<< /Names [(leaf) [3 0 R /Fit]] >>",
    );
    assert_truncated(read_named_destinations(&doc).unwrap().len());
}

// ---- shared nodes: a walk charged by the size of what it reads (#120) ----

/// A root listing `n` distinct nodes, each listing one shared `leaf` three
/// times. Each distinct node adds three visits of the leaf, so the walk visits
/// under four times as many nodes as it has seen, however large the leaf is.
/// `entries` opens the root's and each node's dictionary.
fn wide_shared_leaf(prefix: &[&str], entries: &str, n: usize, leaf: &str) -> PdfDocument {
    let root = prefix.len() + 1;
    let leaf_num = root + n + 1;
    let mut objects: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
    let kids: Vec<String> = (1..=n).map(|i| format!("{} 0 R", root + i)).collect();
    objects.push(format!("<< {entries} /Kids [{}] >>", kids.join(" ")));
    objects.extend(
        (0..n).map(|_| {
            format!("<< {entries} /Kids [{leaf_num} 0 R {leaf_num} 0 R {leaf_num} 0 R] >>")
        }),
    );
    objects.push(leaf.to_string());
    pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>())
}

#[test]
fn read_page_labels_is_charged_by_leaf_size() {
    // 300 nodes over a leaf of 300 entries: reading every listing yields
    // 270,000 entries from about 1,800 array elements in the file.
    let nums: Vec<String> = (0..300).map(|i| format!("{i} << /S /D >>")).collect();
    let doc = wide_shared_leaf(
        &[
            "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        "",
        300,
        &format!("<< /Nums [{}] >>", nums.join(" ")),
    );
    let len = read_page_labels(&doc).unwrap().len();
    assert!(
        len > 0 && len <= 4 * (300 + 3 * 300 + 2 * 300),
        "got {len} entries"
    );
}

#[test]
fn collect_pages_is_charged_by_leaf_size() {
    // Each of 300 nodes lists one page, whose /Contents lists 300 streams,
    // three times.
    let contents: Vec<String> = (0..300).map(|_| "2 0 R".to_string()).collect();
    let doc = wide_shared_leaf(
        &["<< /Type /Catalog /Pages 3 0 R >>", "<< >>"],
        "/Type /Pages",
        300,
        &format!(
            "<< /Type /Page /MediaBox [0 0 100 100] /Contents [{}] >>",
            contents.join(" ")
        ),
    );
    assert_limit(collect_pages(&doc));
    assert_limit(page_count(&doc));
    assert_limit(SELECT_FIRST_PAGE(&doc));
}

#[test]
fn collect_pages_reads_the_wide_shared_leaf_fixture() {
    // The same shape over a page smaller than each node stays within the
    // budget, so the fixture reaches the leaf 900 times.
    let doc = wide_shared_leaf(
        &["<< /Type /Catalog /Pages 3 0 R >>", "<< >>"],
        "/Type /Pages",
        300,
        "<< /Type /Page >>",
    );
    assert_eq!(collect_pages(&doc).unwrap().len(), 900);
    assert_eq!(page_count(&doc).unwrap(), 900);
}

struct Tree {
    prefix: &'static [&'static str],
    inner: fn(usize) -> String,
    deepest: &'static str,
    read: fn(&PdfDocument) -> justpdf_core::Result<usize>,
}

impl Tree {
    fn nested(&self, depth: usize, value: &str) -> PdfDocument {
        chain(
            self.prefix,
            depth - 1,
            |_, next| format!("<< {} >>", (self.inner)(next)),
            &format!("<< {} /Value {value} >>", self.deepest),
        )
    }

    fn assert_reads_64_levels(&self) {
        assert_eq!((self.read)(&self.nested(64, "null")).unwrap(), 1);
        match (self.read)(&self.nested(65, "null")) {
            Err(JustPdfError::LimitExceeded { obj_num, .. }) => {
                assert_eq!(obj_num as usize, self.prefix.len() + 65);
            }
            other => panic!("expected LimitExceeded, got {other:?}"),
        }
    }
}

fn page_tree(read: fn(&PdfDocument) -> justpdf_core::Result<usize>) -> Tree {
    Tree {
        prefix: &["<< /Type /Catalog /Pages 2 0 R >>"],
        inner: |next| format!("/Type /Pages /Kids [{next} 0 R]"),
        deepest: "/Type /Page /MediaBox [0 0 100 100]",
        read,
    }
}

const COLLECT_PAGES: fn(&PdfDocument) -> justpdf_core::Result<usize> =
    |doc| Ok(collect_pages(doc)?.len());
const GET_PAGE: fn(&PdfDocument) -> justpdf_core::Result<usize> =
    |doc| Ok(get_page(doc, 0)?.index + 1);
const SELECT_FIRST_PAGE: fn(&PdfDocument) -> justpdf_core::Result<usize> = |doc| {
    let mut modifier = DocumentModifier::from_document(doc)?;
    modifier.select_pages(&[0])?;
    Ok(collect_pages(&PdfDocument::from_bytes(modifier.build()?)?)?.len())
};

fn field_tree(read: fn(&PdfDocument) -> justpdf_core::Result<usize>) -> Tree {
    Tree {
        prefix: &[
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R] >> >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        inner: |next| format!("/T (a) /Kids [{next} 0 R]"),
        deepest: "/T (b) /FT /Sig /V << /Filter /X >>",
        read,
    }
}

const PARSE_ACROFORM: fn(&PdfDocument) -> justpdf_core::Result<usize> =
    |doc| Ok(parse_acroform(doc)?.unwrap().fields.len());
const DETECT_SIGNATURES: fn(&PdfDocument) -> justpdf_core::Result<usize> =
    |doc| Ok(detect_signatures(doc)?.len());

const OUTLINES: Tree = Tree {
    prefix: &[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Type /Outlines /First 4 0 R >>",
    ],
    inner: |next| format!("/Title (a) /First {next} 0 R"),
    deepest: "/Title (deepest)",
    read: |doc| {
        let mut items = read_outlines(doc)?;
        while items[0].title == "a" {
            items = items.remove(0).children;
        }
        Ok(items.len())
    },
};

const PAGE_LABELS: Tree = Tree {
    prefix: &[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
    ],
    inner: |next| format!("/Kids [{next} 0 R]"),
    deepest: "/Nums [0 << /S /D >>]",
    read: |doc| Ok(read_page_labels(doc)?.len()),
};

const EMBEDDED_FILES: Tree = Tree {
    prefix: &[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
    ],
    inner: |next| format!("/Kids [{next} 0 R]"),
    deepest: "/Names [(a.txt) << /Type /Filespec /F (a.txt) >>]",
    read: |doc| Ok(read_embedded_files(doc)?.len()),
};

const NAMED_DESTINATIONS: Tree = Tree {
    prefix: &[
        "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
    ],
    inner: |next| format!("/Kids [{next} 0 R]"),
    deepest: "/Names [(a) [2 0 R /Fit]]",
    read: |doc| Ok(read_named_destinations(doc)?.len()),
};

#[test]
fn collect_pages_reads_64_levels() {
    page_tree(COLLECT_PAGES).assert_reads_64_levels();
}

#[test]
fn get_page_reads_64_levels() {
    page_tree(GET_PAGE).assert_reads_64_levels();
}

#[test]
fn page_edits_read_64_levels() {
    page_tree(SELECT_FIRST_PAGE).assert_reads_64_levels();
}

#[test]
fn page_count_reads_64_levels_without_a_root_count() {
    page_tree(page_count).assert_reads_64_levels();
}

#[test]
fn parse_acroform_reads_64_levels() {
    field_tree(PARSE_ACROFORM).assert_reads_64_levels();
}

#[test]
fn detect_signatures_reads_64_levels() {
    field_tree(DETECT_SIGNATURES).assert_reads_64_levels();
}

#[test]
fn read_outlines_reads_64_levels() {
    OUTLINES.assert_reads_64_levels();
}

#[test]
fn read_page_labels_reads_64_levels() {
    PAGE_LABELS.assert_reads_64_levels();
}

#[test]
fn read_embedded_files_reads_64_levels() {
    EMBEDDED_FILES.assert_reads_64_levels();
}

#[test]
fn read_named_destinations_reads_64_levels() {
    NAMED_DESTINATIONS.assert_reads_64_levels();
}

#[test]
fn a_widget_of_a_field_is_not_a_level() {
    let form = |fields: usize| {
        chain(
            &[
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R] >> >>",
                "<< /Type /Pages /Kids [] /Count 0 >>",
            ],
            fields,
            |_, next| format!("<< /T (a) /FT /Sig /Kids [{next} 0 R] >>"),
            "<< /Subtype /Widget /FT /Sig /V << /Filter /X >> >>",
        )
    };
    for read in [PARSE_ACROFORM, DETECT_SIGNATURES] {
        assert_eq!(read(&form(64)).unwrap(), 1);
        assert_limit(read(&form(65)));
    }
}

#[test]
fn a_direct_root_counts_as_a_level() {
    let label_tree = |depth: usize| {
        chain(
            &[
                "<< /Type /Catalog /Pages 2 0 R /PageLabels << /Kids [3 0 R] >> >>",
                "<< /Type /Pages /Kids [] /Count 0 >>",
            ],
            depth - 2,
            |_, next| format!("<< /Kids [{next} 0 R] >>"),
            "<< /Nums [0 << /S /D >>] >>",
        )
    };
    assert_eq!(read_page_labels(&label_tree(64)).unwrap().len(), 1);
    assert_limit(read_page_labels(&label_tree(65)));
}

#[test]
fn direct_number_tree_kids_count_as_levels() {
    let label_tree = |objects: usize| {
        chain(
            &[
                "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
                "<< /Type /Pages /Kids [] /Count 0 >>",
            ],
            objects,
            |_, next| {
                format!(
                    "{}<< /Kids [{next} 0 R] >>{}",
                    "<< /Kids [".repeat(10),
                    "] >>".repeat(10)
                )
            },
            "<< /Nums [0 << /S /D >>] >>",
        )
    };
    assert_eq!(read_page_labels(&label_tree(5)).unwrap().len(), 1);
    assert_limit(read_page_labels(&label_tree(6)));
}

#[test]
fn direct_number_tree_kids_side_by_side_do_not_nest() {
    let kids: String = (0..70)
        .map(|i| format!("<< /Nums [{i} << /S /D >>] >> "))
        .collect();
    let doc = chain(
        &[
            "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
        ],
        0,
        |_, _| String::new(),
        &format!("<< /Kids [{kids}] >>"),
    );
    assert_eq!(read_page_labels(&doc).unwrap().len(), 70);
}

fn nested_value(levels: usize) -> String {
    format!(
        "{}{}{}",
        "<< /A ".repeat(levels - 1),
        "[]",
        " >>".repeat(levels - 1)
    )
}

#[test]
fn a_tree_and_its_deepest_object_at_the_limit_fit_a_1_mib_stack() {
    let merged: fn(&PdfDocument) -> justpdf_core::Result<usize> = |doc| {
        let merged = PdfDocument::from_bytes(merge_documents(&[doc], false)?)?;
        Ok(collect_pages(&merged)?.len())
    };
    let colour_space: fn(&PdfDocument) -> justpdf_core::Result<usize> = |doc| {
        let outermost = PdfObject::Reference(IndirectRef {
            obj_num: 1,
            gen_num: 0,
        });
        Ok(ColorSpace::resolve(&outermost, doc).num_components())
    };
    let colour_spaces = chain(
        &[],
        63,
        |_, next| format!("[/Indexed {next} 0 R 0 <00>]"),
        &format!("[/DeviceRGB {}]", nested_value(63)),
    );
    let mut cases: Vec<_> = [
        ("collect_pages", page_tree(COLLECT_PAGES)),
        ("get_page", page_tree(GET_PAGE)),
        ("page_count", page_tree(page_count)),
        ("select_pages", page_tree(SELECT_FIRST_PAGE)),
        ("merge_documents", page_tree(merged)),
        ("parse_acroform", field_tree(PARSE_ACROFORM)),
        ("detect_signatures", field_tree(DETECT_SIGNATURES)),
        ("read_outlines", OUTLINES),
        ("read_page_labels", PAGE_LABELS),
        ("read_embedded_files", EMBEDDED_FILES),
        ("read_named_destinations", NAMED_DESTINATIONS),
    ]
    .map(|(name, tree)| (name, tree.nested(64, &nested_value(63)), tree.read))
    .into();
    cases.push(("ColorSpace::resolve", colour_spaces, colour_space));

    // The main thread of a Windows program has a 1 MiB stack.
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            for (name, doc, read) in cases {
                assert_eq!(read(&doc).unwrap(), 1, "{name}");
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

const LEAF_ENTRIES: usize = 2000;

fn shared_leaf_entries(key: impl Fn(usize) -> String) -> String {
    (0..LEAF_ENTRIES)
        .map(|i| format!("{} 4 0 R ", key(i)))
        .collect()
}

fn assert_stops_within_allowance(len: usize) {
    let most = 4 + (1 << 20) / LEAF_ENTRIES;
    assert!((5..=most).contains(&len), "got {len} entries");
}

fn wide_array() -> String {
    format!("[{}]", "0 ".repeat(LEAF_ENTRIES))
}

#[test]
fn read_page_labels_is_charged_for_a_shared_value() {
    let nums = shared_leaf_entries(|i| i.to_string());
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Nums [{nums}] >>"),
        &format!("<< /S /D /X {} >>", wide_array()),
    ]);
    assert_stops_within_allowance(read_page_labels(&doc).unwrap().len());
}

#[test]
fn read_embedded_files_is_charged_for_a_shared_value() {
    let names = shared_leaf_entries(|i| format!("(a{i})"));
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Names [{names}] >>"),
        &format!("<< /F (a.txt) /X {} >>", wide_array()),
    ]);
    assert_stops_within_allowance(read_embedded_files(&doc).unwrap().len());
}

#[test]
fn read_embedded_files_is_charged_for_a_shared_ef_dictionary() {
    let names: String = (0..LEAF_ENTRIES)
        .map(|i| format!("(a{i}) << /F (a.txt) /EF 4 0 R >> "))
        .collect();
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Names [{names}] >>"),
        &format!("<< /X {} >>", wide_array()),
    ]);
    assert_stops_within_allowance(read_embedded_files(&doc).unwrap().len());
}

#[test]
fn read_named_destinations_is_charged_for_a_shared_value() {
    let names = shared_leaf_entries(|i| format!("(a{i})"));
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Names [{names}] >>"),
        &format!("<< /D [2 0 R /Fit] /X {} >>", wide_array()),
    ]);
    assert_stops_within_allowance(read_named_destinations(&doc).unwrap().len());
}

#[test]
fn read_named_destinations_is_charged_for_a_shared_value_of_the_dests_dictionary() {
    let dests = shared_leaf_entries(|i| format!("/a{i}"));
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Dests 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< {dests} >>"),
        &format!("<< /D [2 0 R /Fit] /X {} >>", wide_array()),
    ]);
    assert_stops_within_allowance(read_named_destinations(&doc).unwrap().len());
}

#[test]
fn page_label_ranges_sharing_one_dictionary_are_all_read() {
    let nums: String = (0..200).map(|i| format!("{} 4 0 R ", i * 10)).collect();
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /PageLabels 3 0 R >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Nums [{nums}] >>"),
        "<< /S /D /P (Appendix A-) >>",
    ]);
    let ranges = read_page_labels(&doc).unwrap();
    assert_eq!(ranges.len(), 200);
    assert_eq!(ranges[199].start_page, 1990);
    assert_eq!(ranges[199].prefix, "Appendix A-");
}

#[test]
fn names_sharing_one_destination_are_all_read() {
    let names: String = (0..200)
        .map(|i| format!("(chapter.{i:03}) 4 0 R "))
        .collect();
    let doc = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /Dests 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        &format!("<< /Names [{names}] >>"),
        "[2 0 R /XYZ 0 792 null]",
    ]);
    let dests = read_named_destinations(&doc).unwrap();
    assert_eq!(dests.len(), 200);
    assert_eq!(dests[199].0, "chapter.199");
    assert_eq!(dests[199].1, dests[0].1);
}

#[test]
fn one_file_attached_under_many_names_is_listed_under_each_after_compression() {
    let mut state = 1u32;
    let incompressible: Vec<u8> = (0..10_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    let base = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>",
    ]);
    for names in [5, 200] {
        let mut modifier = DocumentModifier::from_document(&base).unwrap();
        for i in 0..names {
            let name = format!("copy{i}.bin");
            add_embedded_file(&mut modifier, &name, &incompressible, None, None).unwrap();
        }
        let built = modifier.build().unwrap();
        let (compressed, _) = compress_pdf(&built, &CompressOptions::preset_low()).unwrap();
        let doc = PdfDocument::from_bytes(compressed).unwrap();
        let files = read_embedded_files(&doc).unwrap();
        assert_eq!(files.len(), names);
        let last = files.last().unwrap();
        assert_eq!(last.filename, format!("copy{}.bin", names - 1));
        assert_eq!(last.size, Some(incompressible.len()));
        assert_eq!(last.ef_stream_ref, files[0].ef_stream_ref);
        assert_eq!(extract_file(&doc, last).unwrap(), incompressible);
    }
}

#[test]
fn a_shared_value_does_not_take_the_reads_of_a_shared_node() {
    let fields: String = (0..20).map(|i| format!("{} 0 R ", 5 + i)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [3 0 R 3 0 R] >> >>".to_string(),
        "<< /Type /Pages /Kids [] /Count 0 >>".to_string(),
        format!("<< /T (form) /Kids [{fields}] >>"),
        format!("<< /Contents <{}> >>", "30".repeat(100)),
    ];
    objects.extend((0..20).map(|i| format!("<< /T (s{i}) /FT /Sig /V 4 0 R >>")));
    let form = pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(detect_signatures(&form).unwrap().len(), 40);

    let names: String = (0..20).map(|i| format!("(a{i}) 5 0 R ")).collect();
    let attachments = pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Names << /EmbeddedFiles 3 0 R >> >>",
        "<< /Type /Pages /Kids [] /Count 0 >>",
        "<< /Kids [4 0 R 4 0 R] >>",
        &format!("<< /Names [{names}] >>"),
        "<< /Type /Filespec /F (a-file-name-of-some-length.txt) >>",
    ]);
    assert_eq!(read_embedded_files(&attachments).unwrap().len(), 40);
}

#[test]
fn signature_fields_sharing_a_small_value_are_all_read() {
    let doc = signatures_sharing(&format!("<< /Contents <{}> >>", "30".repeat(1 << 10)), 200);
    assert_eq!(detect_signatures(&doc).unwrap().len(), 200);
}

fn signatures_sharing(value: &str, fields: usize) -> PdfDocument {
    let refs: String = (0..fields).map(|i| format!("{} 0 R ", 4 + i)).collect();
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{refs}] >> >>"),
        "<< /Type /Pages /Kids [] /Count 0 >>".to_string(),
        value.to_string(),
    ];
    objects.extend((0..fields).map(|i| format!("<< /T (s{i}) /FT /Sig /V 3 0 R >>")));
    pdf(&objects.iter().map(String::as_str).collect::<Vec<_>>())
}

#[test]
fn detect_signatures_is_charged_for_a_shared_value() {
    let value = format!("<< /Filter /X /ByteRange {} >>", wide_array());
    assert_limit(detect_signatures(&signatures_sharing(&value, LEAF_ENTRIES)));
}

#[test]
fn detect_signatures_is_charged_for_the_bytes_of_shared_contents() {
    let value = format!("<< /Filter /X /Contents <{}> >>", "30".repeat(20 << 10));
    let read = |fields| detect_signatures(&signatures_sharing(&value, fields));
    let signatures = read(1).unwrap();
    assert_eq!(signatures[0].contents_raw, vec![b'0'; 20 << 10]);
    assert_limit(read(200));
}

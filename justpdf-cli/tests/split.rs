#[path = "../../justpdf-core/tests/common/page.rs"]
mod page;
#[path = "../../justpdf-core/tests/common/pdf.rs"]
mod pdf;

use std::process::{Command, Output};

use justpdf_core::PdfDocument;
use justpdf_core::page::collect_pages;

struct Split {
    output: Output,
    written: Option<Vec<u8>>,
}

impl Split {
    fn contents(&self) -> Vec<String> {
        assert!(self.output.status.success(), "{:?}", self.output);
        let doc = self.document();
        (0..collect_pages(&doc).unwrap().len())
            .map(|index| String::from_utf8(page::page_content(&doc, index)).unwrap())
            .collect()
    }

    fn document(&self) -> PdfDocument {
        PdfDocument::from_bytes(self.written.clone().unwrap()).unwrap()
    }
}

fn split(objects: &[(u32, String)], pages: &str) -> Split {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("in.pdf");
    let out = dir.path().join("out.pdf");
    std::fs::write(&source, pdf::pdf(objects)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_justpdf"))
        .arg("split")
        .arg(&source)
        .args(["--pages", pages, "-o"])
        .arg(&out)
        .output()
        .unwrap();
    Split {
        output,
        written: std::fs::read(&out).ok(),
    }
}

fn nested(root_count: &str) -> Vec<(u32, String)> {
    let node = |first| {
        let kids = format!("[{first} 0 R {} 0 R]", first + 1);
        format!("<< /Type /Pages /Parent 2 0 R /MediaBox [0 0 9 9] /Kids {kids} /Count 2 >>")
    };
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids [10 0 R 20 0 R] {root_count} >>"),
        ),
        (10, node(11)),
        (20, node(21)),
    ];
    for (number, page) in (1..).zip([11, 12, 21, 22]) {
        let parent = page / 10 * 10;
        let content = page + 20;
        objects.push((
            page,
            format!("<< /Type /Page /Parent {parent} 0 R /Contents {content} 0 R >>"),
        ));
        objects.push((
            content,
            format!("<< /Length 5 >>\nstream\npage{number}\nendstream"),
        ));
    }
    objects
}

#[test]
fn split_of_a_nested_page_tree_writes_the_pages_named_and_nothing_of_the_others() {
    for root_count in ["/Count 4", ""] {
        let split = split(&nested(root_count), "3");
        assert_eq!(split.contents(), ["page3"], "{root_count:?}");
        let written = String::from_utf8_lossy(split.written.as_ref().unwrap()).into_owned();
        for other in ["page1", "page2", "page4"] {
            assert!(!written.contains(other), "{root_count:?}: {other}");
        }
    }
}

#[test]
fn split_writes_a_page_named_twice_as_two_pages() {
    let split = split(&nested("/Count 4"), "1,1");
    assert_eq!(split.contents(), ["page1", "page1"]);
    let doc = split.document();
    let pages = collect_pages(&doc).unwrap();
    assert_ne!(pages[0].page_ref, pages[1].page_ref);
}

#[test]
fn split_finds_a_page_behind_one_that_is_missing() {
    let mut objects = nested("/Count 4");
    objects.retain(|(num, _)| *num != 12);
    assert_eq!(split(&objects, "3").contents(), ["page3"]);
}

#[test]
fn split_names_a_page_that_only_the_count_has() {
    let split = split(&nested("/Count 9"), "6");
    assert_eq!(split.output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&split.output.stderr).into_owned();
    assert!(stderr.contains("Page 6 out of range (1-4)"), "{stderr}");
    assert!(split.written.is_none());
}

fn assert_refused(split: &Split, message: &str) {
    assert_eq!(split.output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&split.output.stderr);
    assert!(stderr.contains(message), "{stderr}");
    assert!(split.written.is_none());
}

#[test]
fn split_stops_where_a_missing_node_leaves_the_page_numbers_open() {
    for (root_count, message) in [
        ("/Count 4", "10 0 R cannot be read"),
        ("", "page tree node is not a dict"),
    ] {
        let mut objects = nested(root_count);
        objects.retain(|(num, _)| *num != 10);
        assert_refused(&split(&objects, "3"), message);
    }
}

#[test]
fn split_of_a_page_that_is_missing_stops() {
    let mut objects = nested("/Count 4");
    objects.retain(|(num, _)| *num != 12);
    for pages in ["2", "1-"] {
        assert_refused(&split(&objects, pages), "page index 1 ");
    }
}

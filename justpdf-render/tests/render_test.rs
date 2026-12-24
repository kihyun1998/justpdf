mod common;
#[path = "../../justpdf-core/tests/common/shared_nodes.rs"]
mod shared_nodes;

use std::path::Path;

use justpdf_core::{JustPdfError, PdfDocument};
use justpdf_render::error::RenderError;
#[cfg(feature = "parallel")]
use justpdf_render::render_pages_parallel;
use justpdf_render::{
    OutputFormat, RenderOptions, compute_page_bbox, render_page, render_page_to_pixmap,
    render_page_to_svg,
};
use shared_nodes::{PAGES, shared_node_page_tree};

#[test]
fn test_render_page_produces_png() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        eprintln!("skipping: testpdf.pdf not found");
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions {
        dpi: 72.0,
        ..Default::default()
    };

    let png_data = render_page(&doc, 0, &options).expect("failed to render page 0");

    // Check PNG signature
    assert!(png_data.len() > 8, "PNG output too small");
    assert_eq!(&png_data[..4], &[0x89, b'P', b'N', b'G'], "not a valid PNG");
}

#[test]
fn test_render_page_at_150dpi() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions {
        dpi: 150.0,
        ..Default::default()
    };

    let png_data = render_page(&doc, 0, &options).expect("failed to render at 150 DPI");
    assert!(png_data.len() > 100);
}

#[test]
fn test_render_page_out_of_range() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions::default();

    let count = justpdf_core::page::collect_pages(&doc).unwrap().len();
    let is_out_of_range = |e: &RenderError| {
        matches!(
            e,
            RenderError::Core(JustPdfError::PageOutOfRange { index: 999, count: c })
                if *c == count
        )
    };

    let err = render_page(&doc, 999, &options).unwrap_err();
    assert!(is_out_of_range(&err), "render_page: {err:?}");
    let Err(err) = render_page_to_pixmap(&doc, 999, &options) else {
        panic!("render_page_to_pixmap: expected an error");
    };
    assert!(is_out_of_range(&err), "render_page_to_pixmap: {err:?}");
    let err = render_page_to_svg(&doc, 999).unwrap_err();
    assert!(is_out_of_range(&err), "render_page_to_svg: {err:?}");
}

#[test]
fn the_bbox_of_a_page_past_the_last_is_out_of_range() {
    let doc = common::page("<< >>", "", vec![]);
    let result = compute_page_bbox(&doc, 1);
    assert!(
        matches!(
            result,
            Err(RenderError::Core(JustPdfError::PageOutOfRange {
                index: 1,
                count: 1
            }))
        ),
        "{result:?}"
    );
}

#[cfg(feature = "parallel")]
#[test]
fn pages_rendered_in_parallel_carry_their_own_errors() {
    let doc = common::page("<< >>", "", vec![]);
    let results = render_pages_parallel(&doc, &[0, 99], &RenderOptions::default());
    assert!(
        matches!(
            results[..],
            [
                Ok(_),
                Err(RenderError::Core(JustPdfError::PageOutOfRange {
                    index: 99,
                    count: 1
                }))
            ]
        ),
        "{results:?}"
    );

    let cyclic = common::pdf(&[
        common::Plain("<< /Type /Catalog /Pages 2 0 R >>"),
        common::Plain("<< /Type /Pages /Kids [3 0 R] /Count 5 >>"),
        common::Plain("<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 2 0 R] /Count 5 >>"),
        common::Plain("<< /Type /Page /Parent 3 0 R /MediaBox [0 0 100 100] >>"),
    ]);
    let results = render_pages_parallel(&cyclic, &[1, 0], &RenderOptions::default());
    assert!(
        matches!(
            results[..],
            [
                Err(RenderError::Core(JustPdfError::CircularReference {
                    obj_num: 2,
                    gen_num: 0
                })),
                Ok(_)
            ]
        ),
        "{results:?}"
    );
}

fn shared_node_document() -> PdfDocument {
    let objects = shared_node_page_tree();
    let bodies: Vec<_> = objects
        .iter()
        .map(|(_, body)| common::Plain(body))
        .collect();
    let doc = common::pdf(&bodies);
    assert!(justpdf_core::page::collect_pages(&doc).is_err());
    doc
}

fn two_pages_under_a_count_of_1() -> PdfDocument {
    common::pdf(&[
        common::Plain("<< /Type /Catalog /Pages 2 0 R >>"),
        common::Plain("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 1 >>"),
        common::Plain("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>"),
        common::Plain("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>"),
    ])
}

#[test]
fn a_page_collect_pages_does_not_give_is_rendered_where_get_page_finds_it() {
    let doc = shared_node_document();
    let options = RenderOptions::default();
    let last = PAGES - 1;
    let results = [
        ("render_page", render_page(&doc, last, &options).map(drop)),
        (
            "render_page_to_pixmap",
            render_page_to_pixmap(&doc, last, &options).map(drop),
        ),
        (
            "render_page_to_svg",
            render_page_to_svg(&doc, last).map(drop),
        ),
        ("compute_page_bbox", compute_page_bbox(&doc, last).map(drop)),
    ];
    for (name, result) in results {
        assert!(result.is_ok(), "{name}: {result:?}");
    }
}

#[test]
fn a_page_past_a_count_that_is_too_small_is_rendered() {
    let doc = two_pages_under_a_count_of_1();
    let options = RenderOptions::default();
    render_page(&doc, 1, &options).unwrap();
    let pixmap = render_page_to_pixmap(&doc, 1, &options).unwrap();
    assert_eq!((pixmap.width, pixmap.height), (200, 200));
    let svg = render_page_to_svg(&doc, 1).unwrap();
    assert!(svg.contains("0 0 200 200"), "{svg}");
    compute_page_bbox(&doc, 1).unwrap();
}

#[cfg(feature = "parallel")]
#[test]
fn pages_rendered_in_parallel_are_found_as_one_page_is() {
    let options = RenderOptions::default();
    let shared = shared_node_document();
    let results = render_pages_parallel(&shared, &[0, PAGES - 1], &options);
    assert_eq!(results.iter().filter(|page| page.is_ok()).count(), 2);

    let two = two_pages_under_a_count_of_1();
    let results = render_pages_parallel(&two, &[0, 1], &options);
    assert_eq!(results.iter().filter(|page| page.is_ok()).count(), 2);
}

#[test]
fn test_render_multiple_pages() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions {
        dpi: 72.0,
        ..Default::default()
    };

    // Render first 3 pages
    for i in 0..3 {
        let result = render_page(&doc, i, &options);
        assert!(
            result.is_ok(),
            "failed to render page {i}: {:?}",
            result.err()
        );
    }
}

#[test]
fn test_render_jpeg_output() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions {
        dpi: 72.0,
        format: OutputFormat::Jpeg { quality: 85 },
        ..Default::default()
    };

    let jpeg_data = render_page(&doc, 0, &options).expect("failed to render JPEG");

    // Check JPEG signature (SOI marker)
    assert!(jpeg_data.len() > 2, "JPEG output too small");
    assert_eq!(jpeg_data[0], 0xFF, "not a valid JPEG");
    assert_eq!(jpeg_data[1], 0xD8, "not a valid JPEG");
}

#[test]
fn test_render_all_20_pages() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let options = RenderOptions {
        dpi: 72.0,
        ..Default::default()
    };

    for i in 0..20 {
        let result = render_page(&doc, i, &options);
        assert!(
            result.is_ok(),
            "failed to render page {i}: {:?}",
            result.err()
        );
    }
}

#[test]
fn test_render_page_to_svg() {
    let pdf_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../testpdf.pdf");
    if !pdf_path.exists() {
        eprintln!("skipping: testpdf.pdf not found");
        return;
    }

    let doc = PdfDocument::open(&pdf_path).expect("failed to open PDF");
    let svg = render_page_to_svg(&doc, 0).expect("failed to render SVG");

    assert!(
        svg.starts_with("<?xml") || svg.starts_with("<svg"),
        "SVG output should start with <?xml or <svg, got: {}",
        &svg[..svg.len().min(80)],
    );
    assert!(
        svg.contains("<svg"),
        "SVG output should contain <svg element"
    );
    assert!(
        svg.contains("</svg>"),
        "SVG output should contain closing </svg>"
    );
    assert!(svg.len() > 100, "SVG output too small: {} bytes", svg.len());
}

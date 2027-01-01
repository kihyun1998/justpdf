#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/file.rs"]
mod file;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/redact.rs"]
mod redact;

use bytes::contains;
use file::{assert_not_in_file, stream};
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::error::JustPdfError;
use justpdf_core::object::PdfObject;
use justpdf_core::writer::{DocumentModifier, PageBuilder, incremental_save};
use justpdf_core::{PdfDocument, Result};
use pdf::pdf;
use redact::{document, with_redactions_applied};

const ERASED: &str = "ERASED-7.125";
const DRAW: &str = "q 200 0 0 200 0 0 cm /Im Do Q";
const IMAGE: &str = "/Resources << /XObject << /Im 10 0 R >> >>";
const REDACTED: &str = "/Annots [6 0 R]";
const ALSO_REDACTED: &str = "/Annots [7 0 R]";

fn image() -> String {
    image_of(ERASED)
}

fn image_of(samples: &str) -> String {
    let entries = "/Type /XObject /Subtype /Image /Height 1 /BitsPerComponent 8 \
                   /ColorSpace /DeviceGray";
    stream(&format!("{entries} /Width {}", samples.len()), samples)
}

fn form(entries: &str, content: &str) -> String {
    let entries = format!("/Type /XObject /Subtype /Form /BBox [0 0 200 200] {entries}");
    stream(&entries, content)
}

fn tiling(entries: &str, content: &str) -> String {
    let entries = format!(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 9 9] \
         /XStep 9 /YStep 9 {entries}"
    );
    stream(&entries, content)
}

fn painted() -> String {
    format!("0 0 5 5 re f % {ERASED}")
}

fn source(catalog: &str, pages_node: &str, pages: &[&str], objects: &[(u32, String)]) -> Vec<u8> {
    let redact = "<< /Type /Annot /Subtype /Redact /Rect [0 0 200 200] >>";
    let mut all = vec![(6, redact.to_string()), (7, redact.to_string())];
    all.extend_from_slice(objects);
    let pages: Vec<String> = pages.iter().map(|page| page.to_string()).collect();
    document(catalog, pages_node, 20, &pages, &all)
}

fn redact_pages(source: &[u8], pages: &[usize]) -> Result<DocumentModifier> {
    let doc = PdfDocument::from_bytes(source.to_vec())?;
    let mut modifier = DocumentModifier::from_document(&doc)?;
    for &page in pages {
        apply_redactions(&mut modifier, &doc, page)?;
    }
    Ok(modifier)
}

fn built(source: &[u8], pages: &[usize]) -> Vec<u8> {
    redact_pages(source, pages).unwrap().build().unwrap()
}

#[track_caller]
fn assert_gone(source: &[u8], pages: &[usize]) -> PdfDocument {
    let source_doc = PdfDocument::from_bytes(source.to_vec()).unwrap();
    assert!(holds(&source_doc, ERASED), "the source does not hold it");
    let output = built(source, pages);
    assert_not_in_file(&output, ERASED.as_bytes());
    PdfDocument::from_bytes(output).unwrap()
}

#[track_caller]
fn assert_stays(source: &[u8], pages: &[usize]) -> PdfDocument {
    let output = PdfDocument::from_bytes(built(source, pages)).unwrap();
    assert!(holds(&output, ERASED), "the output does not hold it");
    output
}

fn holds(doc: &PdfDocument, text: &str) -> bool {
    doc.object_refs().any(|r| {
        let object = doc.resolve(&r).unwrap();
        let decoded = object.as_stream().map(|(dict, data)| {
            let decoded = doc.decode_stream(dict, data).unwrap();
            contains(&decoded, text.as_bytes())
        });
        decoded.unwrap_or(false) || contains(format!("{object}").as_bytes(), text.as_bytes())
    })
}

fn at(doc: &PdfDocument, object: u32, keys: &[&str]) -> PdfObject {
    let named = |num| {
        let r = doc.object_refs().find(|r| r.obj_num == num);
        r.map_or(PdfObject::Null, |r| doc.resolve(&r).unwrap())
    };
    keys.iter().fold(named(object), |value, key| {
        let entry = match &value {
            PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict.get(key.as_bytes()),
            _ => None,
        };
        match entry {
            Some(PdfObject::Reference(r)) => named(r.obj_num),
            entry => entry.cloned().unwrap_or(PdfObject::Null),
        }
    })
}

#[test]
fn an_erased_image_leaves_an_inherited_resources() {
    let page = format!("/Contents 4 0 R {REDACTED}");
    let source = source("", IMAGE, &[&page], &[(4, stream("", DRAW)), (10, image())]);
    let output = assert_gone(&source, &[0]);
    let left = at(&output, 2, &["Resources", "XObject"]);
    assert!(!format!("{left}").contains("/Im"), "{left}");
}

#[test]
fn an_erased_image_leaves_what_another_page_names_and_does_not_draw() {
    let objects = [
        (4, stream("", DRAW)),
        (10, image()),
        (11, "<< /XObject << /Im 10 0 R >> >>".to_string()),
    ];
    let shared = "/Resources 11 0 R";
    for resources in [shared, IMAGE] {
        let page = format!("/Contents 4 0 R {REDACTED} {resources}");
        let source = source("", "", &[&page, resources], &objects);
        let output = assert_gone(&source, &[0]);
        let left = at(&output, 21, &["Resources", "XObject"]);
        assert!(!format!("{left}").contains("/Im"), "{resources}: {left}");
    }
}

#[test]
fn an_erased_image_leaves_a_form_that_names_it_and_does_not_draw_it() {
    let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
    let other = "/Contents 5 0 R /Resources << /XObject << /Fm 12 0 R >> >>";
    let objects = [
        (4, stream("", DRAW)),
        (5, stream("", "/Fm Do")),
        (10, image()),
        (12, form(IMAGE, "0 0 1 1 re f")),
    ];
    let source = source("", "", &[&page, other], &objects);
    let output = assert_gone(&source, &[0]);
    assert!(!at(&output, 12, &[]).is_null(), "the form goes");
    let left = at(&output, 12, &["Resources", "XObject"]);
    assert!(!format!("{left}").contains("/Im"), "{left}");
}

#[test]
fn a_reference_of_the_structure_tree_does_not_keep_an_erased_image() {
    let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
    let objects = [
        (4, stream("", DRAW)),
        (10, image()),
        (13, "<< /Type /StructTreeRoot /K 14 0 R >>".to_string()),
        (
            14,
            "<< /Type /StructElem /S /Figure /P 13 0 R /Pg 20 0 R \
             /K << /Type /OBJR /Obj 10 0 R >> >>"
                .to_string(),
        ),
    ];
    let source = source("/StructTreeRoot 13 0 R", "", &[&page], &objects);
    let output = assert_gone(&source, &[0]);
    let element = at(&output, 14, &["K"]);
    assert!(format!("{element}").contains("/Obj 10 0 R"), "{element}");
}

#[test]
fn the_pattern_of_a_removed_fill_goes_with_the_operator_that_selects_it() {
    let resources = "/Resources << /Pattern << /P 15 0 R >> >>";
    for (select, paint) in [("/Pattern cs /P scn", "f"), ("/Pattern CS /P SCN", "S")] {
        let page = format!("/Contents 4 0 R {REDACTED} {resources}");
        let content = format!("{select} 0 0 200 200 re {paint}");
        let objects = [(4, stream("", &content)), (15, tiling("", &painted()))];
        let output = assert_gone(&source("", "", &[&page], &objects), &[0]);
        let left = at(&output, 20, &["Resources", "Pattern"]);
        assert!(!format!("{left}").contains("/P"), "{select}: {left}");
        let (dict, data) = match at(&output, 20, &["Contents"]) {
            PdfObject::Stream { dict, data } => (dict, data),
            other => panic!("{other}"),
        };
        let content = output.decode_stream(&dict, &data).unwrap();
        let operator = select.rsplit(' ').next().unwrap();
        assert!(!contains(&content, operator.as_bytes()), "{select}");
    }
}

#[test]
fn a_pattern_goes_with_the_text_it_painted_and_stays_for_a_stencil() {
    let resources = "/Resources << /Pattern << /P 15 0 R >> /XObject << /St 16 0 R >> >>";
    let stencil = stream(
        "/Type /XObject /Subtype /Image /ImageMask true /Width 8 /Height 1 /BitsPerComponent 1",
        "a",
    );
    let text = "/Pattern cs /P scn BT /F 12 Tf 20 20 Td (text) Tj ET";
    let drawn = "/Pattern cs /P scn q 50 0 0 50 0 0 cm /St Do Q";
    let page = format!("/Contents 4 0 R {REDACTED} {resources}");
    let with = |content: &str| {
        let objects = [
            (4, stream("", content)),
            (15, tiling("", &painted())),
            (16, stencil.clone()),
        ];
        source("", "", &[&page], &objects)
    };
    assert_gone(&with(text), &[0]);
    assert_stays(&with(drawn), &[0]);
}

#[test]
fn an_inline_image_that_says_twice_whether_it_is_a_stencil_is_what_it_says_last() {
    let resources = "/Resources << /Pattern << /P 15 0 R >> >>";
    let page = format!("/Contents 4 0 R {REDACTED} {resources}");
    let other = format!("/Contents 5 0 R {resources}");
    for (keys, is_stencil) in [
        ("/IM true /ImageMask false", false),
        ("/ImageMask true /IM false", false),
        ("/IM false /ImageMask true", true),
        ("/ImageMask false /IM true", true),
    ] {
        let image = format!("BI /W 8 /H 1 /BPC 1 /CS /G {keys} ID a EI");
        let drawn = format!("/Pattern cs /P scn q 50 0 0 50 0 0 cm {image} Q");
        let objects = [
            (4, stream("", "/Pattern cs /P scn 0 0 200 200 re f")),
            (5, stream("", &drawn)),
            (15, tiling("", &painted())),
        ];
        let source = source("", "", &[&page, &other], &objects);
        let output = PdfDocument::from_bytes(built(&source, &[0])).unwrap();
        assert_eq!(holds(&output, ERASED), is_stencil, "{keys}");
    }
}

#[test]
fn the_group_of_a_soft_mask_nothing_is_painted_under_goes_and_the_rest_of_the_state_stays() {
    let state = "<< /ca 0.5 /SMask << /S /Luminosity /G 16 0 R >> >>";
    let group = form("/Group << /S /Transparency /CS /DeviceGray >>", &painted());
    let objects = [
        (4, stream("", "/G gs 0 0 50 50 re f")),
        (16, group),
        (17, state.to_string()),
    ];
    for resources in [
        "/Resources << /ExtGState << /G 17 0 R >> >>".to_string(),
        format!("/Resources << /ExtGState << /G {state} >> >>"),
    ] {
        let page = format!("/Contents 4 0 R {REDACTED} {resources}");
        for source in [
            source("", "", &[&page], &objects),
            source(
                "",
                &resources,
                &[&format!("/Contents 4 0 R {REDACTED}")],
                &objects,
            ),
        ] {
            let output = assert_gone(&source, &[0]);
            let left = at(&output, 20, &["Resources", "ExtGState", "G"]);
            assert_eq!(format!("{left}"), "<< /ca 0.5 >>");
        }
    }
}

const TAGGED: &str = "/Span /P1 BDC BT /F 12 Tf 20 20 Td (text) Tj ET EMC";

fn list() -> String {
    format!("<< /ActualText ({ERASED}) /Lang (en) >>")
}

#[test]
fn a_property_list_leaves_an_inherited_resources() {
    let direct = format!("/Resources << /Properties << /P1 {} >> >>", list());
    let by_reference = "/Resources << /Properties << /P1 12 0 R /P2 12 0 R >> >>";
    for resources in [&direct, by_reference] {
        let page = format!("/Contents 4 0 R {REDACTED}");
        let mut objects = vec![(4, stream("", TAGGED))];
        if resources.contains("12 0 R") {
            objects.push((12, list()));
        }
        let output = assert_gone(&source("", resources, &[&page, ""], &objects), &[0]);
        let left = at(&output, 20, &["Resources", "Properties", "P1"]);
        assert_eq!(format!("{left}"), "<< /Lang (en) >>");
        let left = at(&output, 2, &["Resources", "Properties"]);
        assert!(!format!("{left}").contains("/P"), "{left}");
    }
}

type Case = (&'static str, String, &'static str, Vec<(u32, String)>);

fn used_by_two_pages() -> [Case; 4] {
    [
        ("image", IMAGE.to_string(), DRAW, vec![(10, image())]),
        (
            "pattern",
            "/Resources << /Pattern << /P 15 0 R >> >>".to_string(),
            "/Pattern cs /P scn 0 0 200 200 re f",
            vec![(15, tiling("", &painted()))],
        ),
        (
            "indirect property list",
            "/Resources << /Properties << /P1 12 0 R >> >>".to_string(),
            TAGGED,
            vec![(12, list())],
        ),
        (
            "direct property list",
            format!("/Resources << /Properties << /P1 {} >> >>", list()),
            TAGGED,
            Vec::new(),
        ),
    ]
}

#[test]
fn what_another_page_uses_stays_until_redactions_are_applied_there_too() {
    for (case, resources, content, mut objects) in used_by_two_pages() {
        objects.extend([(4, stream("", content)), (5, stream("", content))]);
        let pages = [
            format!("/Contents 4 0 R {REDACTED}"),
            format!("/Contents 5 0 R {ALSO_REDACTED}"),
        ];
        let source = source("", &resources, &[&pages[0], &pages[1]], &objects);
        println!("{case}");
        assert_stays(&source, &[0]);
        assert_stays(&source, &[1]);
        assert_gone(&source, &[0, 1]);
        assert_gone(&source, &[1, 0]);
    }
}

#[test]
fn a_direct_list_only_another_page_uses_is_not_copied_with_the_resources() {
    let resources = format!(
        "/Resources << /Properties << /P1 {} /Q << /ActualText (other) >> >> >>",
        list()
    );
    let objects = [
        (
            4,
            stream(
                "",
                "/Span /Q BDC BT /F 12 Tf 20 20 Td (text) Tj ET EMC 1 0 0 rg",
            ),
        ),
        (5, stream("", TAGGED)),
    ];
    let pages = [
        format!("/Contents 4 0 R {REDACTED}"),
        format!("/Contents 5 0 R {ALSO_REDACTED}"),
    ];
    let source = source("", &resources, &[&pages[0], &pages[1]], &objects);
    assert_stays(&source, &[0]);
    assert_gone(&source, &[0, 1]);
    assert_gone(&source, &[1, 0]);
}

#[test]
fn what_only_a_page_deleted_later_used_goes() {
    let page = format!("/Contents 4 0 R {REDACTED}");
    let objects = [(4, stream("", DRAW)), (10, image())];
    let source = source("", IMAGE, &[&page, "/Contents 4 0 R"], &objects);
    let (_, mut modifier) = with_redactions_applied(&source);
    modifier.delete_page(1).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
}

#[test]
fn an_image_another_page_draws_through_another_stream_stays() {
    let in_scope = "/Resources << /XObject << /Im 10 0 R >> >>";
    let type3 = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                 /FirstChar 65 /LastChar 67 /Widths [1 1 1] \
                 /CharProcs << /a 12 0 R /b 13 0 R /c 15 0 R >> \
                 /Encoding << /Differences [65 /a /b /c] >> \
                 /Resources << /XObject << /Im 10 0 R >> >> >>";
    let under_mask = "/ExtGState << /G << /SMask << /S /Luminosity /G 12 0 R >> >> >>";
    let cases: Vec<(&str, String, String, String, bool)> = vec![
        (
            "a form without /Resources",
            "/XObject << /Im 10 0 R /Fm 12 0 R >>".into(),
            "/Fm Do".into(),
            form("", DRAW),
            true,
        ),
        (
            "a form with its own",
            "/XObject << /Fm 12 0 R >>".into(),
            "/Fm Do".into(),
            form(in_scope, DRAW),
            true,
        ),
        (
            "a tile",
            "/Pattern << /P 12 0 R >>".into(),
            "/Pattern cs /P scn 0 0 9 9 re f".into(),
            tiling(in_scope, DRAW),
            true,
        ),
        (
            "a tile selected and not painted with",
            "/Pattern << /P 12 0 R >>".into(),
            "/Pattern cs /P scn 0 g 0 0 9 9 re f".into(),
            tiling(in_scope, DRAW),
            false,
        ),
        (
            "a tile selected for fills under a stroke",
            "/Pattern << /P 12 0 R >>".into(),
            "/Pattern cs /P scn 0 0 9 9 re S".into(),
            tiling(in_scope, DRAW),
            false,
        ),
        (
            "a tile a glyph that sets no colour is filled with",
            format!("/Pattern << /P 12 0 R >> /Font << /T {type3} >>"),
            "/Pattern cs /P scn BT /T 9 Tf (C) Tj ET".into(),
            tiling(in_scope, DRAW),
            true,
        ),
        (
            "the group of a soft mask over a path that paints nothing",
            under_mask.into(),
            "/G gs 0 0 9 9 re W n".into(),
            form(in_scope, DRAW),
            false,
        ),
        (
            "the group of a soft mask",
            under_mask.into(),
            "/G gs 0 0 9 9 re f".into(),
            form(in_scope, DRAW),
            true,
        ),
        (
            "a group without /Resources selected in a form of its own scope",
            format!("{under_mask} /XObject << /Im 10 0 R /Fm 14 0 R >>"),
            "/G gs /Fm Do".into(),
            form("", DRAW),
            true,
        ),
        (
            "the group of a soft mask restored before the paint",
            under_mask.into(),
            "q /G gs Q 0 0 9 9 re f".into(),
            form(in_scope, DRAW),
            false,
        ),
        (
            "a Type3 glyph",
            format!("/Font << /T {type3} >>"),
            "BT /T 9 Tf (A) Tj ET".into(),
            stream("", &format!("1 0 d0 {DRAW}")),
            true,
        ),
        (
            "a Type3 glyph that is not shown",
            format!("/Font << /T {type3} >>"),
            "BT /T 9 Tf (B) Tj ET".into(),
            stream("", &format!("1 0 d0 {DRAW}")),
            false,
        ),
    ];
    for (case, resources, content, drawing, is_used) in cases {
        let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
        let other = format!("/Contents 5 0 R /Resources << {resources} >>");
        let objects = [
            (4, stream("", DRAW)),
            (5, stream("", &content)),
            (10, image()),
            (12, drawing),
            (13, stream("", "1 0 d0 0 0 1 1 re f")),
            (15, stream("", "1 0 0 0 1 1 d1 0 g 0 0 1 1 re f")),
            (
                14,
                form("/Resources << /XObject << /Im 99 0 R >> >>", "0 0 1 1 re f"),
            ),
        ];
        let source = source("", "", &[&page, &other], &objects);
        println!("{case}");
        if is_used {
            assert_stays(&source, &[0]);
        } else {
            assert_gone(&source, &[0]);
        }
    }
}

#[test]
fn an_image_an_annotation_of_another_page_shows_stays() {
    let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
    let objects = |states: &str| {
        [
            (4, stream("", DRAW)),
            (10, image()),
            (12, form(IMAGE, DRAW)),
            (
                13,
                format!("<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << {states} >> >>"),
            ),
        ]
    };
    for states in ["/N 12 0 R", "/N << /On 12 0 R >>", "/D 12 0 R"] {
        let source = source("", "", &[&page, "/Annots [13 0 R]"], &objects(states));
        assert_stays(&source, &[0]);
    }
}

#[test]
fn an_image_a_kept_form_of_the_page_draws_stays() {
    let resources = "/Resources << /XObject << /Im 10 0 R /Fm 12 0 R >> >>";
    let content = "q 20 0 0 20 0 0 cm /Im Do Q 1 0 0 1 150 150 cm /Fm Do";
    let corner = "<< /Type /Annot /Subtype /Redact /Rect [0 0 20 20] >>";
    let page = format!("/Contents 4 0 R /Annots [8 0 R] {resources}");
    let objects = [
        (4, stream("", content)),
        (8, corner.to_string()),
        (10, image()),
        (12, form("", DRAW)),
    ];
    let output = assert_stays(&source("", "", &[&page], &objects), &[0]);
    let left = at(&output, 20, &["Resources", "XObject", "Im"]);
    assert!(left.is_stream(), "{left}");
}

#[test]
fn the_image_and_the_text_of_a_removed_form_go() {
    let inner = form(IMAGE, &format!("{DRAW} % {ERASED}"));
    let resources = "/Resources << /XObject << /Im 10 0 R /Fm 12 0 R >> >>";
    let page = format!("/Contents 4 0 R {REDACTED}");
    let objects = [
        (4, stream("", "1 0 0 1 0 0 cm 9 0 0 9 0 0 cm /Fm Do")),
        (10, image()),
        (12, inner),
    ];
    assert_gone(&source("", resources, &[&page, ""], &objects), &[0]);
}

fn with_a_page_that_cannot_be_decoded(resources: &str) -> Vec<u8> {
    let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
    let other = format!("/Contents 5 0 R {resources}");
    let objects = [
        (4, stream("", DRAW)),
        (5, stream("/Filter /FlateDecode", "not deflated")),
        (10, image()),
        (11, image_of("another image")),
    ];
    source("", "", &[&page, "", &other], &objects)
}

#[test]
fn a_page_that_has_to_be_read_and_cannot_be_is_an_error_that_changes_nothing() {
    let source = with_a_page_that_cannot_be_decoded(IMAGE);
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let error = apply_redactions(&mut modifier, &doc, 0).unwrap_err();
    let JustPdfError::AnnotationError { detail } = error else {
        panic!("{error}");
    };
    assert!(detail.contains("page 2"), "{detail}");
    assert!(detail.contains("22 0 R"), "{detail}");

    let untouched = DocumentModifier::from_document(&doc).unwrap();
    assert_eq!(modifier.writer().objects.len(), doc.object_refs().count());
    let saved = incremental_save(&doc, modifier).unwrap();
    assert_eq!(saved, incremental_save(&doc, untouched).unwrap());
}

#[test]
fn a_page_that_cannot_be_read_and_does_not_lead_to_the_erased_image_is_no_error() {
    let other_image = "/Resources << /XObject << /Im 11 0 R >> >>";
    let source = with_a_page_that_cannot_be_decoded(other_image);
    assert!(contains(&source, ERASED.as_bytes()));
    assert!(!contains(&built(&source, &[0]), ERASED.as_bytes()));
}

#[test]
fn a_form_that_cannot_be_decoded_is_an_error_only_where_it_leads_to_the_erased_image() {
    let broken = |entries: &str| {
        let entries =
            format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {entries} /Filter /FlateDecode");
        stream(&entries, "not deflated")
    };
    let own = "/Resources << /XObject << >> >>";
    let inherits = "/Pattern cs /P scn /Fm Do";
    for (entries, content, is_error) in [
        (IMAGE, "/Fm Do", true),
        ("", "/Fm Do", true),
        (own, "/Fm Do", false),
        (own, inherits, true),
    ] {
        let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
        let other = "/Contents 5 0 R /Resources << /XObject << /Im 10 0 R /Fm 12 0 R >> \
                     /Pattern << /P 15 0 R >> >>";
        let objects = [
            (4, stream("", DRAW)),
            (5, stream("", content)),
            (10, image()),
            (12, broken(entries)),
            (15, tiling(IMAGE, DRAW)),
        ];
        let result = redact_pages(&source("", "", &[&page, other], &objects), &[0]);
        assert_eq!(result.is_err(), is_error, "{entries} {content}");
    }
}

#[test]
fn forms_that_draw_each_other_end() {
    let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
    let other = "/Contents 5 0 R /Resources << /XObject << /A 12 0 R >> >>";
    for (entries, select) in [("", ""), ("/Group << /S /Transparency >>", "/M gs ")] {
        let entries = format!(
            "{entries} /Resources << /XObject << /A 12 0 R /B 13 0 R /Im 10 0 R >> \
             /ExtGState << /M << /SMask << /S /Alpha /G 14 0 R >> >> >> >>"
        );
        let objects = [
            (4, stream("", DRAW)),
            (5, stream("", "/A Do")),
            (10, image()),
            (12, form(&entries, &format!("{select}/B Do"))),
            (13, form(&entries, &format!("{select}/A Do"))),
            (14, form("", "0 0 9 9 re f")),
        ];
        assert_gone(&source("", "", &[&page, other], &objects), &[0]);
    }
}

#[test]
fn a_second_redaction_of_the_page_leaves_nothing_behind() {
    for (case, resources, content, mut objects) in used_by_two_pages() {
        objects.push((4, stream("", content)));
        let page = format!("/Contents 4 0 R {REDACTED}");
        println!("{case}");
        assert_gone(&source("", &resources, &[&page, ""], &objects), &[0, 0]);
    }
}

#[test]
fn a_page_changed_after_it_was_read_is_read_again() {
    let resources = "/Resources << /XObject << /Im 10 0 R /Im1 11 0 R >> >>";
    let pages = [
        format!("/Contents 4 0 R {REDACTED}"),
        format!("/Contents 5 0 R {ALSO_REDACTED}"),
        "/Contents 8 0 R".to_string(),
    ];
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let objects = [
        (4, stream("", "q 9 0 0 9 0 0 cm /Im1 Do Q")),
        (5, stream("", DRAW)),
        (8, stream("", "")),
        (10, image()),
        (11, image_of("another image")),
    ];
    let doc = PdfDocument::from_bytes(source("", resources, &pages, &objects)).unwrap();
    let drawing = PdfObject::Stream {
        dict: Default::default(),
        data: DRAW.as_bytes().to_vec(),
    };
    for (is_changed, by_the_writer) in [(false, false), (true, false), (true, true)] {
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        apply_redactions(&mut modifier, &doc, 0).unwrap();
        if is_changed && by_the_writer {
            modifier.writer().set_object(8, drawing.clone());
        } else if is_changed {
            modifier.set_object(8, drawing.clone());
        }
        apply_redactions(&mut modifier, &doc, 1).unwrap();
        let output = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert_eq!(holds(&output, ERASED), is_changed, "{by_the_writer}");
    }
}

#[test]
fn an_erased_shading_leaves_an_inherited_resources() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 1] /Function \
         << /FunctionType 2 /Domain [0 1] /N 1 >> /Note ({ERASED}) >>"
    );
    let gradient = "<< /Type /Pattern /PatternType 2 /Shading 11 0 R >>";
    let by_reference = "/Shading << /Sh 11 0 R >>".to_string();
    let direct = format!("/Shading << /Sh {shading} >>");
    let pattern = format!("/Pattern << /P {gradient} >> /Shading << /Unused 11 0 R >>");
    let in_a_category_object = "/Shading 14 0 R".to_string();
    let named_by_a_pattern = format!("{by_reference} /Pattern << /P 15 0 R >>");
    for (resources, content) in [
        (&by_reference, "/Sh sh"),
        (&direct, "/Sh sh"),
        (&pattern, "/Pattern cs /P scn 0 0 200 200 re f"),
        (&in_a_category_object, "/Sh sh"),
        (&named_by_a_pattern, "/Sh sh"),
    ] {
        let resources = format!("/Resources << {resources} >>");
        let mut objects = vec![(4, stream("", content)), (5, stream("", content))];
        if resources.contains("14 0 R") {
            objects.extend([(14, "<< /Sh 11 0 R >>".into()), (11, shading.clone())]);
        }
        if resources.contains("15 0 R") {
            objects.push((15, gradient.to_string()));
        }
        if resources.contains("11 0 R") {
            objects.push((11, shading.clone()));
        }
        let pages = [
            format!("/Contents 4 0 R {REDACTED}"),
            format!("/Contents 5 0 R {ALSO_REDACTED}"),
        ];
        let used = source("", &resources, &[&pages[0], &pages[1]], &objects);
        assert_stays(&used, &[0]);
        assert_gone(&used, &[0, 1]);
        let unused = source("", &resources, &[&pages[0], ""], &objects);
        assert_gone(&unused, &[0]);
    }
}

#[test]
fn a_soft_mask_kept_content_is_painted_under_stays() {
    let resources = "/Resources << /ExtGState << /G << /SMask << /S /Luminosity /G 16 0 R >> \
                     >> >> >>";
    let corner = "<< /Type /Annot /Subtype /Redact /Rect [0 0 20 20] >>";
    let objects = [
        (4, stream("", "/G gs 0 0 9 9 re f 100 100 9 9 re f")),
        (8, corner.to_string()),
        (16, form("", &painted())),
    ];
    let page = format!("/Contents 4 0 R /Annots [8 0 R] {resources}");
    assert_stays(&source("", "", &[&page], &objects), &[0]);
}

#[test]
fn the_image_mask_of_an_erased_image_goes_with_every_name_of_it() {
    let masked = image_of("shown").replace("/Width", "/SMask 11 0 R /Width");
    let resources = "/Resources << /XObject << /Im 10 0 R /Mask 11 0 R >> >>";
    let pages = [
        format!("/Contents 4 0 R {REDACTED}"),
        "/Contents 5 0 R".to_string(),
    ];
    for (content, stays) in [("", false), ("/Mask Do", true), ("/Im Do", true)] {
        let objects = [
            (4, stream("", DRAW)),
            (5, stream("", content)),
            (10, masked.clone()),
            (11, image()),
        ];
        let source = source("", resources, &[&pages[0], &pages[1]], &objects);
        if stays {
            assert_stays(&source, &[0]);
        } else {
            assert_gone(&source, &[0]);
        }
    }
}

#[test]
fn an_output_that_failed_does_not_lose_what_has_to_be_checked() {
    let resources = "/Resources << /XObject << /Im 10 0 R >> >>";
    let pages = [
        format!("/Contents 4 0 R {REDACTED}"),
        "/Contents 5 0 R".to_string(),
    ];
    let objects = [(4, stream("", DRAW)), (5, stream("", DRAW)), (10, image())];
    let source = source("", resources, &[&pages[0], &pages[1]], &objects);
    let (_, mut modifier) = with_redactions_applied(&source);
    let mut dict = justpdf_core::object::PdfDict::new();
    dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
    let data = b"no deflate data".to_vec();
    modifier.set_object(5, PdfObject::Stream { dict, data });
    assert!(modifier.pack_object_streams(100).is_err());
    let error = modifier.build().unwrap_err().to_string();
    assert!(error.contains("page 1"), "{error}");
}

#[test]
fn a_page_that_came_to_inherit_other_resources_is_read_again() {
    let other = "/Resources << /XObject << /Im1 11 0 R >> >>";
    let stamp = "<< /Type /Annot /Subtype /Stamp /Rect [0 0 9 9] /AP << /N 12 0 R >> >>";
    let pages = [
        format!("/Contents 4 0 R {REDACTED} {other}"),
        "/Contents 5 0 R /Annots [9 0 R]".to_string(),
        format!("/Contents 8 0 R {ALSO_REDACTED} {IMAGE}"),
    ];
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let objects = [
        (4, stream("", "q 9 0 0 9 0 0 cm /Im1 Do Q")),
        (5, stream("", DRAW)),
        (8, stream("", DRAW)),
        (9, stamp.to_string()),
        (10, image()),
        (11, image_of("another image")),
        (12, form(other, "/Im1 Do")),
    ];
    let doc = PdfDocument::from_bytes(source("", "", &pages, &objects)).unwrap();
    for inherits in [false, true] {
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        apply_redactions(&mut modifier, &doc, 0).unwrap();
        if inherits {
            let image = at(&doc, 20 + 2, &["Resources"]);
            let mut node = modifier.find_object_pub(2).unwrap().clone();
            let PdfObject::Dict(dict) = &mut node else {
                panic!("{node}");
            };
            dict.insert(b"Resources".to_vec(), image);
            modifier.set_object(2, node);
        }
        apply_redactions(&mut modifier, &doc, 2).unwrap();
        let output = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert_eq!(holds(&output, ERASED), inherits);
    }
}

#[test]
fn a_shared_state_loses_the_soft_mask_dictionary_whose_group_goes() {
    let resources = "/Resources << /ExtGState << /G 17 0 R >> >>";
    let page = format!("/Contents 4 0 R {REDACTED}");
    let objects = [
        (4, stream("", "/G gs 0 0 50 50 re f")),
        (16, form("", &painted())),
        (17, "<< /ca 0.5 /SMask 18 0 R >>".to_string()),
        (18, "<< /S /Luminosity /G 16 0 R >>".to_string()),
    ];
    let output = assert_gone(&source("", resources, &[&page, ""], &objects), &[0]);
    let left = at(&output, 2, &["Resources", "ExtGState", "G"]);
    assert_eq!(format!("{left}"), "<< /ca 0.5 >>");
}

#[test]
fn an_erased_pattern_leaves_the_resources_of_the_form_fields() {
    let pattern = format!(
        "<< /Type /Pattern /PatternType 2 /Note ({ERASED}) /Shading << /ShadingType 2 \
         /ColorSpace /DeviceGray /Coords [0 0 1 1] /Function \
         << /FunctionType 2 /Domain [0 1] /N 1 >> >> >>"
    );
    let named = "<< /Pattern << /P 15 0 R >> >>";
    let form = format!("/AcroForm << /Fields [] /DR {named} >>");
    let page = format!("/Contents 4 0 R {REDACTED} /Resources {named}");
    let content = "/Pattern cs /P scn 0 0 200 200 re f";
    let objects = [(4, stream("", content)), (15, pattern)];
    let output = assert_gone(&source(&form, "", &[&page], &objects), &[0]);
    let left = at(&output, 1, &["AcroForm", "DR", "Pattern"]);
    assert!(!format!("{left}").contains("/P"), "{left}");
}

#[test]
fn a_layer_only_erased_content_named_stays_for_what_else_belongs_to_it() {
    let layer = "<< /Type /OCG /Name (Layer) >>";
    let own = "/Resources << /Properties << /MC0 13 0 R >> >>";
    let page = format!("/Contents 4 0 R {REDACTED} /Resources << /XObject << /Fm 12 0 R >> >>");
    let other = "/Contents 5 0 R /Resources << /XObject << /Im 10 0 R /Fm 14 0 R >> \
                 /Properties << /MC1 15 0 R /MC0 13 0 R >> >>";
    let objects = [
        (4, stream("", "/Fm Do")),
        (5, stream("", DRAW)),
        (10, image().replace("/Width", "/OC 13 0 R /Width")),
        (12, form(own, "/OC /MC0 BDC 0 0 200 200 re f EMC")),
        (13, layer.to_string()),
        (14, form("/OC 13 0 R", "0 0 9 9 re f")),
        (15, "<< /Type /OCMD /OCGs 13 0 R >>".to_string()),
    ];
    let output = built(&source("", "", &[&page, other], &objects), &[0]);
    let output = PdfDocument::from_bytes(output).unwrap();
    assert_eq!(at(&output, 12, &[]), PdfObject::Null);
    for (object, key) in [(10, "OC"), (14, "OC"), (15, "OCGs")] {
        let named = at(&output, object, &[key, "Type"]);
        assert_eq!(named, PdfObject::Name(b"OCG".to_vec()), "{object}");
    }
}

#[test]
fn what_a_page_deleted_before_used_goes() {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 1] /Function \
         << /FunctionType 2 /Domain [0 1] /N 1 >> /Note ({ERASED}) >>"
    );
    let gradient = format!("<< /Type /Pattern /PatternType 2 /Shading {shading} >>");
    for (resources, content) in [
        (format!("/Shading << /Sh {shading} >>"), "/Sh sh"),
        (
            format!("/Pattern << /P {gradient} >>"),
            "/Pattern cs /P scn 0 0 200 200 re f",
        ),
    ] {
        let resources = format!("/Resources << {resources} >>");
        let page = format!("/Contents 4 0 R {REDACTED}");
        let own = format!("{page} {resources}");
        let objects = [(4, stream("", content))];
        for source in [
            source("", "", &[&own, ""], &objects),
            source("", &resources, &[&page, ""], &objects),
        ] {
            let doc = PdfDocument::from_bytes(source).unwrap();
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.delete_page(0).unwrap();
            apply_redactions(&mut modifier, &doc, 0).unwrap();
            assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
        }
    }
}

#[test]
fn what_a_page_uses_is_read_again_after_the_pages_were_reordered() {
    let resources = format!("/Resources << /Properties << /P1 {} >> >>", list());
    let first = format!("/Contents 4 0 R {REDACTED}");
    let second = format!("/Contents 4 0 R {ALSO_REDACTED}");
    let pages = [&first, &second, "/Contents 4 0 R"];
    let source = source("", &resources, &pages, &[(4, stream("", TAGGED))]);
    let (doc, mut modifier) = with_redactions_applied(&source);
    modifier.reorder_pages(&[2, 1, 0]).unwrap();
    apply_redactions(&mut modifier, &doc, 1).unwrap();
    let output = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
    assert!(holds(&output, ERASED));
}

#[test]
fn a_page_that_runs_a_stream_too_often_to_tell_says_so() {
    let text = format!("BT /F 9 Tf ({}) Tj ET", "a".repeat(20_000));
    for (runs, is_error) in [(40, false), (60, true)] {
        let content: String = (0..runs).map(|mode| format!("{mode} Tr /Fm Do ")).collect();
        let page = format!("/Contents 4 0 R {REDACTED} {IMAGE}");
        let other = "/Contents 5 0 R /Resources << /XObject << /Im 10 0 R /Fm 12 0 R >> >>";
        let objects = [
            (4, stream("", DRAW)),
            (5, stream("", &content)),
            (10, image()),
            (12, form("", &text)),
        ];
        let result = redact_pages(&source("", "", &[&page, other], &objects), &[0]);
        let error = result.err().map(|error| error.to_string());
        assert_eq!(error.is_some(), is_error, "{error:?}");
        if let Some(error) = error {
            assert!(error.contains("page 1"), "{error}");
            assert!(error.contains("object 12 is run too often"), "{error}");
        }
    }
}

fn written_in_place() -> [(&'static str, String, &'static str); 3] {
    let shading = format!(
        "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 1] /Function \
         << /FunctionType 2 /Domain [0 1] /N 1 >> /Note ({ERASED}) >>"
    );
    let gradient = format!("<< /Type /Pattern /PatternType 2 /Shading {shading} >>");
    [
        (
            "property list",
            format!("/Resources << /Properties << /P1 {} >> >>", list()),
            TAGGED,
        ),
        (
            "shading",
            format!("/Resources << /Shading << /Sh {shading} >> >>"),
            "/Sh sh",
        ),
        (
            "pattern",
            format!("/Resources << /Pattern << /P {gradient} >> >>"),
            "/Pattern cs /P scn 0 0 200 200 re f",
        ),
    ]
}

fn below_the_root_with(resources: &str, content: &str) -> Vec<u8> {
    let pages = [
        format!("/Contents 4 0 R {REDACTED}"),
        format!("/Contents 5 0 R {ALSO_REDACTED}"),
    ];
    let objects = [(4, stream("", content)), (5, stream("", content))];
    source("", resources, &[&pages[0], &pages[1], ""], &objects)
}

const ONE_NODE: &str = "[3 0 R]";
const A_NODE_LISTED_TWICE: &str = "[3 0 R 3 0 R]";

fn below_a_node_with(resources: &str, content: &str, nodes: &str) -> Vec<u8> {
    let page = |entries: &str| format!("<< /Type /Page /Parent 3 0 R {entries} >>");
    let redact = "<< /Type /Annot /Subtype /Redact /Rect [0 0 200 200] >>";
    pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!("<< /Type /Pages /Kids {nodes} /MediaBox [0 0 200 200] >>"),
        ),
        (
            3,
            format!("<< /Type /Pages /Parent 2 0 R /Kids [20 0 R 21 0 R 22 0 R] {resources} >>"),
        ),
        (4, stream("", content)),
        (5, stream("", content)),
        (6, redact.to_string()),
        (7, redact.to_string()),
        (20, page(&format!("/Contents 4 0 R {REDACTED}"))),
        (21, page(&format!("/Contents 5 0 R {ALSO_REDACTED}"))),
        (22, page("")),
    ])
}

type Edit = fn(&mut DocumentModifier) -> Result<()>;

const REBUILT: [(&str, Edit); 2] = [
    ("reorder", |modifier| modifier.reorder_pages(&[2, 1, 0])),
    ("select", |modifier| modifier.select_pages(&[2, 1, 0])),
];

#[test]
fn a_value_written_in_place_goes_when_the_last_page_that_used_it_goes_after_a_page_edit() {
    for (case, resources, content) in written_in_place() {
        for source in [
            below_the_root_with(&resources, content),
            below_a_node_with(&resources, content, ONE_NODE),
        ] {
            for (edit, rebuild) in REBUILT {
                println!("{case}, {edit}");
                let (_, mut modifier) = with_redactions_applied(&source);
                rebuild(&mut modifier).unwrap();
                modifier.delete_page(1).unwrap();
                assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
            }
            println!("{case}, left out");
            let (_, mut modifier) = with_redactions_applied(&source);
            modifier.select_pages(&[0, 2]).unwrap();
            assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
        }
    }
}

#[test]
fn a_value_written_in_place_stays_for_the_page_that_uses_it_after_a_page_edit() {
    for (case, resources, content) in written_in_place() {
        let source = below_a_node_with(&resources, content, ONE_NODE);
        for (edit, rebuild) in REBUILT {
            println!("{case}, {edit}");
            let (_, mut modifier) = with_redactions_applied(&source);
            rebuild(&mut modifier).unwrap();
            let output = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
            let category = resources
                .split('/')
                .nth(2)
                .unwrap()
                .trim_end_matches(" << ");
            let used = at(&output, 21, &["Resources", category]);
            assert!(format!("{used}").contains(ERASED), "{used}");
        }
    }
}

#[test]
fn a_value_written_in_place_goes_with_redactions_before_and_after_a_page_edit() {
    for (case, resources, content) in written_in_place() {
        let source = below_a_node_with(&resources, content, ONE_NODE);
        let doc = PdfDocument::from_bytes(source).unwrap();
        for (edit, rebuild) in REBUILT {
            for edited_after in 0..=2 {
                println!("{case}, {edit} after {edited_after} redactions");
                let mut modifier = DocumentModifier::from_document(&doc).unwrap();
                for page in 0..2 {
                    if page == edited_after {
                        rebuild(&mut modifier).unwrap();
                    }
                    apply_redactions(&mut modifier, &doc, page).unwrap();
                }
                if edited_after == 2 {
                    rebuild(&mut modifier).unwrap();
                }
                assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
            }
        }
    }
}

#[test]
fn a_value_written_in_place_in_a_node_listed_twice_goes_after_a_page_edit() {
    for (case, resources, content) in written_in_place() {
        let source = below_a_node_with(&resources, content, A_NODE_LISTED_TWICE);
        println!("{case}");
        let (_, mut modifier) = with_redactions_applied(&source);
        modifier.delete_page(1).unwrap();
        modifier.delete_page(3).unwrap();
        assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());

        let (_, mut modifier) = with_redactions_applied(&source);
        let blank = PageBuilder::new(200.0, 200.0);
        modifier.insert_page(0, blank).unwrap();
        modifier.delete_page(2).unwrap();
        modifier.delete_page(4).unwrap();
        assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());

        let doc = PdfDocument::from_bytes(source).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.delete_page(2).unwrap();
        for page in 0..2 {
            apply_redactions(&mut modifier, &doc, page).unwrap();
        }
        assert_not_in_file(&modifier.build().unwrap(), ERASED.as_bytes());
    }
}

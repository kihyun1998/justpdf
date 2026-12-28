//! What the strip knobs of `compress_pdf` remove, and what they leave because the
//! document declares PDF/A, PDF/UA or associated files (#58).

#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/file.rs"]
mod file;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/timeout.rs"]
mod timeout;

use bytes::contains;
use file::{assert_not_in_file, stream};
use justpdf_core::PdfDocument;
use justpdf_core::embedded_file::{extract_file, read_embedded_files};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::writer::{CompressOptions, CompressStats, compress_pdf};
use timeout::within_10s;

const INVOICE: &str = "<rsm:CrossIndustryInvoice>INVOICE</rsm:CrossIndustryInvoice>";
const SCRIPT: &str = "<< /S /JavaScript /JS (SCRIPT) >>";
const EMBEDDED: &str = "/Names << /EmbeddedFiles << /Names [(invoice.xml) 10 0 R] >> >>";
const TAGGED: &str = "/StructTreeRoot << /Type /StructTreeRoot >> /MarkInfo << /Marked true >>";
const INTENTS: &str = "/OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 >>]";

fn invoice() -> [(u32, String); 2] {
    [
        (
            10,
            "<< /Type /Filespec /F (invoice.xml) /EF << /F 11 0 R >> /AFRelationship /Data >>"
                .into(),
        ),
        (11, stream("/Type /EmbeddedFile", INVOICE)),
    ]
}

fn xmp(description: &str) -> (u32, String) {
    let packet = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         {description}</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>"
    );
    (12, stream("/Type /Metadata /Subtype /XML", &packet))
}

fn pdfa(part: &str, level: &str) -> (u32, String) {
    xmp(&format!(
        "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
         pdfaid:part=\"{part}\" pdfaid:conformance=\"{level}\"/>"
    ))
}

fn pdfua() -> (u32, String) {
    xmp(
        "<rdf:Description rdf:about=\"\" xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\">\
         <pdfuaid:part>1</pdfuaid:part></rdf:Description>",
    )
}

fn owned(objects: &[(u32, &str)]) -> Vec<(u32, String)> {
    objects
        .iter()
        .map(|(n, body)| (*n, body.to_string()))
        .collect()
}

fn document(catalog: &str, page: &str, objects: &[(u32, String)]) -> Vec<u8> {
    let mut all = vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {page} >>"),
        ),
    ];
    all.extend_from_slice(objects);
    pdf::pdf(&all)
}

struct Output {
    bytes: Vec<u8>,
    doc: PdfDocument,
    stats: CompressStats,
}

fn compress(file: &[u8], options: &CompressOptions) -> Output {
    let (bytes, stats) = compress_pdf(file, options).unwrap();
    let doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
    Output { bytes, doc, stats }
}

fn high(file: &[u8]) -> Output {
    compress(file, &CompressOptions::preset_high())
}

fn extreme(file: &[u8]) -> Output {
    compress(file, &CompressOptions::preset_extreme())
}

impl Output {
    fn object(&self, obj_num: u32) -> PdfObject {
        self.doc
            .resolve(&IndirectRef {
                obj_num,
                gen_num: 0,
            })
            .unwrap()
    }

    fn value(&self, value: &PdfObject) -> PdfObject {
        match value {
            PdfObject::Reference(r) => self.doc.resolve(r).unwrap(),
            direct => direct.clone(),
        }
    }

    fn dict(&self, obj_num: u32) -> PdfDict {
        match self.object(obj_num) {
            PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict,
            other => panic!("object {obj_num} is {other:?}"),
        }
    }

    fn catalog_has(&self, keys: &[&str]) -> Vec<bool> {
        let catalog = self.dict(1);
        keys.iter()
            .map(|key| catalog.contains_key(key.as_bytes()))
            .collect()
    }

    fn attachments(&self) -> Vec<Vec<u8>> {
        read_embedded_files(&self.doc)
            .unwrap()
            .iter()
            .map(|spec| extract_file(&self.doc, spec).unwrap())
            .collect()
    }

    fn preserved(&self) -> Option<&str> {
        self.stats.conformance_preserved.as_deref()
    }

    fn uris(&self, value: &PdfObject) -> Vec<String> {
        match self.value(value) {
            PdfObject::Array(actions) => actions.iter().flat_map(|a| self.uris(a)).collect(),
            PdfObject::Dict(action) => {
                let uri = action.get_string(b"URI").expect("an action without a URI");
                let mut uris = vec![String::from_utf8(uri.to_vec()).unwrap()];
                if let Some(next) = action.get(b"Next") {
                    uris.extend(self.uris(next));
                }
                uris
            }
            other => panic!("not an action: {other:?}"),
        }
    }
}

#[test]
fn a_factur_x_invoice_keeps_its_file_and_its_declarations() {
    let fx = "<rdf:Description rdf:about=\"\" xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" \
              xmlns:fx=\"urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#\">\
              <pdfaid:part>3</pdfaid:part><pdfaid:conformance>B</pdfaid:conformance>\
              <fx:DocumentFileName>factur-x.xml</fx:DocumentFileName></rdf:Description>";
    let mut objects = invoice().to_vec();
    objects.push(xmp(fx));
    let file = document(
        &format!("/Metadata 12 0 R /AF [10 0 R] {INTENTS} {EMBEDDED}"),
        "",
        &objects,
    );
    for output in [high(&file), extreme(&file)] {
        assert_eq!(
            output.catalog_has(&["Metadata", "OutputIntents", "AF"]),
            [true; 3]
        );
        assert_eq!(output.attachments(), [INVOICE.as_bytes()]);
        let PdfObject::Stream { dict, data } = output.object(12) else {
            panic!("the XMP is not a stream");
        };
        assert!(dict.contains_key(b"Filter"), "the XMP was not encoded");
        let packet = output.doc.decode_stream(&dict, &data).unwrap();
        assert!(contains(&packet, b"fx:DocumentFileName"));
        assert_eq!(output.preserved(), Some("PDF/A-3B, associated files"));
        assert_eq!(output.stats.metadata_items_stripped, 0);
    }
}

#[test]
fn the_structure_tree_stays_only_for_level_a_and_pdf_ua() {
    let keys = ["Metadata", "OutputIntents", "StructTreeRoot", "MarkInfo"];
    for (declaration, kept, label) in [
        (pdfa("2", "A"), [true, true, true, true], "PDF/A-2A"),
        (pdfa("2", "B"), [true, true, false, false], "PDF/A-2B"),
        (pdfua(), [true, false, true, true], "PDF/UA-1"),
    ] {
        let file = document(
            &format!("/Metadata 12 0 R {INTENTS} {TAGGED}"),
            "",
            &[declaration],
        );
        for output in [high(&file), extreme(&file)] {
            assert_eq!(output.catalog_has(&keys), kept, "{label}");
            assert_eq!(output.preserved(), Some(label));
        }
    }
}

#[test]
fn a_declaration_is_read_in_every_form_xmp_writes_it() {
    for (description, label) in [
        (
            "<rdf:Description pdfaid:conformance='u' pdfaid:part='2'/>",
            Some("PDF/A-2U"),
        ),
        (
            "<rdf:Description dc:title=\"a > b\"\n pdfaid:part = \"4\" pdfaid:rev=\"2020\"></rdf:Description>",
            Some("PDF/A-4"),
        ),
        (
            "<rdf:Description><pdfaid:part >\n 1 \n</pdfaid:part></rdf:Description>",
            Some("PDF/A-1"),
        ),
        (
            "<rdf:Description pdfuaid:part=\"1\"><pdfaid:part>3</pdfaid:part>\
             <pdfaid:conformance>A</pdfaid:conformance></rdf:Description>",
            Some("PDF/A-3A, PDF/UA-1"),
        ),
        ("<!-- <x/> <pdfaid:part>3</pdfaid:part> -->", None),
        ("<x><![CDATA[<x/> <pdfaid:part>3</pdfaid:part>]]></x>", None),
        ("<rdf:Description pdfaid:part=\"\"/>", None),
        ("<rdf:Description><pdfaid:part/></rdf:Description>", None),
        (
            "<rdf:Description><pdfaProperty:name>pdfaid:part</pdfaProperty:name></rdf:Description>",
            None,
        ),
        ("<rdf:Description dc:title=\"pdfaid:part=3", None),
    ] {
        let output = high(&document("/Metadata 12 0 R", "", &[xmp(description)]));
        assert_eq!(output.preserved(), label, "{description}");
        assert_eq!(output.catalog_has(&["Metadata"]), [label.is_some()]);
    }
}

#[test]
fn a_declared_document_still_loses_what_its_standard_does_not_need() {
    let page = "/Thumb 13 0 R /PieceInfo << >> /LastModified (D:2026) /AA << /O 14 0 R >>";
    let file = document(
        &format!("/Metadata 12 0 R /PieceInfo << >> /OpenAction {SCRIPT} /AF [10 0 R] {EMBEDDED}"),
        page,
        &[
            invoice().to_vec(),
            vec![
                pdfa("3", "B"),
                (13, stream("", "thumbnail")),
                (14, SCRIPT.into()),
            ],
        ]
        .concat(),
    );
    let output = extreme(&file);
    assert_eq!(output.catalog_has(&["PieceInfo", "OpenAction"]), [false; 2]);
    assert_eq!(output.dict(3).len(), 3, "{:?}", output.dict(3));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert_eq!(output.stats.metadata_items_stripped, 6);
}

#[test]
fn the_report_is_set_only_where_a_knob_held_something_back() {
    let extras_only = CompressOptions {
        strip_extras: true,
        ..CompressOptions::preset_low()
    };
    let declared = document("/Metadata 12 0 R", "", &[pdfa("3", "B")]);
    for options in [CompressOptions::preset_medium(), extras_only.clone()] {
        assert_eq!(compress(&declared, &options).preserved(), None);
    }
    assert_eq!(high(&declared).preserved(), Some("PDF/A-3B"));

    let associated = document("/AF [10 0 R]", "", &invoice());
    assert_eq!(high(&associated).preserved(), None);
    let output = extreme(&associated);
    assert_eq!(output.preserved(), Some("associated files"));
    assert!(contains(&output.bytes, b"INVOICE"));

    let mut objects = invoice().to_vec();
    objects.push(pdfa("3", "B"));
    let on_the_page = document("/Metadata 12 0 R", "/AF [10 0 R]", &objects);
    let output = compress(&on_the_page, &extras_only);
    assert_eq!(output.preserved(), Some("PDF/A-3B"));
    assert!(output.dict(3).contains_key(b"AF"));
}

#[test]
fn an_embedded_file_no_standard_needs_leaves_with_every_reference_to_it() {
    for (catalog, page, others) in [
        ("", "/AF [10 0 R]", vec![]),
        ("/AF []", "/AF 13 0 R", vec![(13, "[10 0 R]")]),
        ("", "/AF 10 0 R", vec![]),
        ("", "/PZ 1 /Custom [<< /AF [10 0 R] >>]", vec![]),
        (
            "/StructTreeRoot 13 0 R",
            "",
            vec![(13, "<< /Type /StructTreeRoot /K << /S /P /AF 10 0 R >> >>")],
        ),
    ] {
        let mut objects = invoice().to_vec();
        objects.extend(owned(&others));
        let options = CompressOptions {
            strip_metadata: false,
            ..CompressOptions::preset_extreme()
        };
        let output = compress(
            &document(&format!("{catalog} {EMBEDDED}"), page, &objects),
            &options,
        );
        assert_not_in_file(&output.bytes, b"INVOICE");
        assert!(output.attachments().is_empty());
        assert_eq!(output.stats.metadata_items_stripped, 2, "{page} {others:?}");
        assert_eq!(output.preserved(), None);
    }
}

#[test]
fn a_stream_loses_its_reference_and_keeps_its_data() {
    let mut objects = invoice().to_vec();
    objects.push((13, stream("/AF [10 0 R]", "0 0 9 9 re f")));
    let output = extreme(&document(EMBEDDED, "/Contents 13 0 R", &objects));
    assert_not_in_file(&output.bytes, b"INVOICE");
    let content = output.object(13);
    let (dict, data) = content.as_stream().unwrap();
    assert!(!dict.contains_key(b"AF"));
    assert_eq!(data, b"0 0 9 9 re f");
}

#[test]
fn an_association_with_a_file_outside_the_document_stays() {
    let mut objects = invoice().to_vec();
    objects.push((
        13,
        "[10 0 R << /Type /Filespec /F (outside.xml) >>]".to_string(),
    ));
    let output = extreme(&document(EMBEDDED, "/AF 13 0 R", &objects));
    assert_not_in_file(&output.bytes, b"INVOICE");
    assert!(contains(&output.bytes, b"outside.xml"));
}

#[test]
fn a_file_attachment_annotation_keeps_its_file() {
    let page = "/AF [10 0 R] /Annots [<< /Type /Annot /Subtype /FileAttachment \
                /Rect [0 0 20 20] /FS 10 0 R /AF [10 0 R] >>]";
    let output = extreme(&document(EMBEDDED, page, &invoice()));
    assert!(output.attachments().is_empty());
    let page = output.dict(3);
    assert!(!page.contains_key(b"AF"));
    let annotation = page.get_array(b"Annots").unwrap()[0].as_dict().unwrap();
    assert!(!annotation.contains_key(b"AF"));
    let spec = output.value(annotation.get(b"FS").unwrap());
    let file = spec.as_dict().unwrap().get_dict(b"EF").unwrap();
    let file = output.value(file.get(b"F").unwrap());
    let (dict, data) = file.as_stream().unwrap();
    assert_eq!(
        output.doc.decode_stream(dict, data).unwrap(),
        INVOICE.as_bytes()
    );
}

#[test]
fn a_script_is_removed_wherever_an_action_can_stand() {
    let annotation = "/Annots [<< /Type /Annot /Subtype /Link /Rect [0 0 20 20]";
    for (catalog, page, others) in [
        (
            format!("/Names << /JavaScript << /Names [(a) {SCRIPT}] >> >>"),
            "".into(),
            vec![],
        ),
        (format!("/OpenAction {SCRIPT}"), "".into(), vec![]),
        ("/OpenAction 20 0 R".into(), "".into(), vec![]),
        ("/AA << /WC 20 0 R /WS 20 0 R >>".into(), "".into(), vec![]),
        ("".into(), "/AA << /O 20 0 R >>".into(), vec![]),
        ("".into(), format!("{annotation} /A 20 0 R >>]"), vec![]),
        (
            "".into(),
            format!("{annotation} /AA << /E {SCRIPT} >> >>]"),
            vec![],
        ),
        (
            "".into(),
            format!("{annotation} /AA 21 0 R >>]"),
            vec![(21, "<< /E 20 0 R >>")],
        ),
        (
            "/AcroForm << /Fields [21 0 R] >>".into(),
            "".into(),
            vec![(21, "<< /FT /Tx /T (total) /AA << /C 20 0 R >> >>")],
        ),
        (
            "/Outlines 21 0 R".into(),
            "".into(),
            vec![
                (21, "<< /First 22 0 R /Last 23 0 R /Count 2 >>"),
                (
                    22,
                    "<< /Title (one) /Parent 21 0 R /Next 23 0 R /A 20 0 R >>",
                ),
                (23, "<< /Title (two) /Parent 21 0 R /Prev 22 0 R >>"),
            ],
        ),
        (
            "/OpenAction 20 0 R".into(),
            "".into(),
            vec![(21, "/JavaScript"), (20, "<< /S 21 0 R /JS (SCRIPT) >>")],
        ),
    ] {
        let mut objects = vec![(20, SCRIPT.to_string())];
        objects.retain(|(n, _)| others.iter().all(|(other, _)| n != other));
        objects.extend(owned(&others));
        let output = extreme(&document(&catalog, &page, &objects));
        assert_not_in_file(&output.bytes, b"SCRIPT");
        assert_eq!(
            output.stats.metadata_items_stripped, 1,
            "{catalog} {page} {others:?}"
        );
        let page = output.dict(3);
        if let Some(annotations) = page.get_array(b"Annots") {
            let annotation = annotations[0].as_dict().unwrap();
            assert!(!annotation.contains_key(b"A") && !annotation.contains_key(b"AA"));
        }
        if output.dict(1).contains_key(b"Outlines") {
            assert_eq!(output.dict(22).get_ref(b"Next").unwrap().obj_num, 23);
        }
    }
}

#[test]
fn other_actions_stay() {
    let actions = "/A << /S /URI /URI (link) >> \
                   /AA << /E << /S /URI /URI (enter) >> /X << /S /JavaScript /JS (SCRIPT) >> >>";
    let nothing = "<< /Subtype /Widget /AA << >> /AF [] >>";
    let page = format!(
        "/Annots [<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] {actions} >> {nothing}]"
    );
    let output = extreme(&document("/OpenAction [3 0 R /Fit]", &page, &[]));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert_eq!(output.stats.metadata_items_stripped, 1);
    assert_eq!(output.dict(1).get_array(b"OpenAction").unwrap().len(), 2);
    let annotations = output.dict(3).get_array(b"Annots").unwrap().to_vec();
    assert_eq!(annotations[1].as_dict().unwrap().len(), 3);
    let annotation = annotations[0].as_dict().unwrap();
    assert_eq!(output.uris(annotation.get(b"A").unwrap()), ["link"]);
    let additional = annotation.get_dict(b"AA").unwrap();
    assert_eq!(additional.len(), 1);
    assert_eq!(output.uris(additional.get(b"E").unwrap()), ["enter"]);
}

#[test]
fn a_chain_keeps_its_other_actions_in_order() {
    for (head, others, uris, removed) in [
        ("<< /S /URI /URI (a) /Next 20 0 R >>", vec![], vec!["a"], 1),
        (
            "<< /S /URI /URI (a) /Next [20 0 R << /S /URI /URI (b) >> 20 0 R] >>",
            vec![],
            vec!["a", "b"],
            2,
        ),
        (
            "<< /S /URI /URI (a) /Next 21 0 R >>",
            vec![(21, "[20 0 R << /S /URI /URI (b) >>]")],
            vec!["a", "b"],
            1,
        ),
        (
            "<< /S /URI /URI (a) /Next 21 0 R >>",
            vec![(21, "[20 0 R]")],
            vec!["a"],
            1,
        ),
        (
            "<< /S /JavaScript /JS (SCRIPT) /Next << /S /URI /URI (a) >> >>",
            vec![],
            vec!["a"],
            1,
        ),
        (
            "<< /S /JavaScript /JS (SCRIPT) /Next [21 0 R 23 0 R] >>",
            vec![
                (21, "<< /S /JavaScript /JS (SCRIPT) /Next 22 0 R >>"),
                (
                    22,
                    "<< /S /URI /URI (a) /Next [<< /S /URI /URI (b) >> 20 0 R] >>",
                ),
                (23, "<< /S /URI /URI (c) >>"),
            ],
            vec!["a", "b", "c"],
            2,
        ),
        (
            "<< /S /JavaScript /JS (SCRIPT) /Next [21 0 R 21 0 R] >>",
            vec![
                (21, "<< /S /JavaScript /JS (SCRIPT) /Next 22 0 R >>"),
                (22, "<< /S /URI /URI (a) >>"),
            ],
            vec!["a", "a"],
            1,
        ),
        (
            "<< /S /JavaScript /JS (SCRIPT) /Next [21 0 R null << /S /URI /URI (a) >>] >>",
            vec![],
            vec!["a"],
            1,
        ),
        (
            "<< /S /URI /URI (a) /Next << /S /JavaScript /JS (SCRIPT) \
             /Next [21 0 R << /S /URI /URI (c) >>] >> >>",
            vec![(21, "<< /S /URI /URI (b) >>")],
            vec!["a", "b", "c"],
            1,
        ),
    ] {
        let mut objects = vec![(20, SCRIPT.to_string())];
        objects.extend(owned(&others));
        let output = extreme(&document(&format!("/OpenAction {head}"), "", &objects));
        assert_not_in_file(&output.bytes, b"SCRIPT");
        let action = output.dict(1).get(b"OpenAction").unwrap().clone();
        assert_eq!(output.uris(&action), uris, "{head} {others:?}");
        assert_eq!(
            output.stats.metadata_items_stripped, removed,
            "{head} {others:?}"
        );
    }
}

#[test]
fn a_shared_script_is_removed_from_every_place_that_uses_it() {
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /A 21 0 R /AA 24 0 R >>";
    let page = format!("/Annots [{link} {link}]");
    let objects = [
        (20, SCRIPT.to_string()),
        (
            21,
            "<< /S /JavaScript /JS (SCRIPT) /Next [22 0 R 23 0 R 20 0 R] >>".to_string(),
        ),
        (22, "<< /S /URI /URI (a) >>".to_string()),
        (23, "<< /S /URI /URI (b) /Next 20 0 R >>".to_string()),
        (24, "<< /E 20 0 R /X 21 0 R >>".to_string()),
    ];
    let output = extreme(&document("/OpenAction 22 0 R", &page, &objects));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert_eq!(
        output.uris(output.dict(1).get(b"OpenAction").unwrap()),
        ["a"]
    );
    for annotation in output.dict(3).get_array(b"Annots").unwrap() {
        let annotation = annotation.as_dict().unwrap();
        assert_eq!(output.uris(annotation.get(b"A").unwrap()), ["a", "b"]);
        let additional = output.value(annotation.get(b"AA").unwrap());
        let additional = additional.as_dict().unwrap();
        assert_eq!(additional.len(), 1);
        assert_eq!(output.uris(additional.get(b"X").unwrap()), ["a", "b"]);
    }
    assert_eq!(output.stats.metadata_items_stripped, 5);
}

#[test]
fn a_shared_group_with_nothing_left_leaves_every_place_that_uses_it() {
    let link = "<< /Type /Annot /Subtype /Link /Rect [0 0 20 20] /AA 21 0 R >>";
    let objects = [
        (20, SCRIPT.to_string()),
        (21, "<< /E 20 0 R >>".to_string()),
    ];
    let output = extreme(&document("", &format!("/Annots [{link} {link}]"), &objects));
    for annotation in output.dict(3).get_array(b"Annots").unwrap() {
        assert!(!annotation.as_dict().unwrap().contains_key(b"AA"));
    }
    assert_eq!(output.stats.metadata_items_stripped, 1);
}

#[test]
fn a_cycle_of_actions_ends() {
    for (objects, uris) in [
        (
            vec![(21, "<< /S /JavaScript /JS (SCRIPT) /Next 21 0 R >>")],
            None,
        ),
        (
            vec![
                (
                    21,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [22 0 R 23 0 R] >>",
                ),
                (22, "<< /S /JavaScript /JS (SCRIPT) /Next 21 0 R >>"),
                (23, "<< /S /URI /URI (a) >>"),
            ],
            Some(vec!["a"]),
        ),
        (
            vec![
                (
                    21,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [22 0 R 23 0 R] >>",
                ),
                (
                    22,
                    "<< /S /URI /URI (a) /Next 21 0 R /A 21 0 R /AA 22 0 R >>",
                ),
                (
                    23,
                    "<< /S /URI /URI (b) /Next << /S /JavaScript /Next 22 0 R >> >>",
                ),
            ],
            Some(vec![]),
        ),
    ] {
        let file = document("/OpenAction 21 0 R", "", &owned(&objects));
        let output = within_10s("a cycle of actions", move || extreme(&file));
        assert_not_in_file(&output.bytes, b"SCRIPT");
        assert_eq!(output.catalog_has(&["OpenAction"]), [uris.is_some()]);
        if let Some(uris) = uris
            && !uris.is_empty()
        {
            let action = output.dict(1).get(b"OpenAction").unwrap().clone();
            assert_eq!(output.uris(&action), uris);
        }
    }
}

#[test]
fn a_chain_that_splits_in_two_at_every_step_stays_within_bounds() {
    const STEPS: u32 = 60;
    let mut objects: Vec<(u32, String)> = (100..100 + STEPS)
        .map(|n| {
            let next = n + 1;
            (
                n,
                format!("<< /S /JavaScript /JS (SCRIPT) /Next [{next} 0 R {next} 0 R] >>"),
            )
        })
        .collect();
    objects.push((100 + STEPS, "<< /S /URI /URI (a) >>".to_string()));
    let file = document("/OpenAction 100 0 R", "", &objects);
    let input = file.len();
    let output = within_10s("the chain", move || extreme(&file));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert!(output.dict(1).contains_key(b"OpenAction"));
    assert!(
        output.bytes.len() < input + (2 << 20),
        "{}",
        output.bytes.len()
    );
}

#[test]
fn a_long_chain_reached_from_every_link_stays_within_bounds() {
    const LINKS: u32 = 5_000;
    let mut objects = Vec::new();
    let mut links = String::new();
    for i in 0..LINKS {
        let (script, uri) = (100 + 2 * i, 101 + 2 * i);
        let next = if i + 1 < LINKS { script + 2 } else { uri };
        objects.push((
            script,
            format!("<< /S /JavaScript /JS (SCRIPT) /Next [{next} 0 R {uri} 0 R] >>"),
        ));
        objects.push((uri, "<< /S /URI /URI (a) >>".to_string()));
        links.push_str(&format!("<< /Subtype /Link /A {script} 0 R >> "));
    }
    let file = document("", &format!("/Annots [{links}]"), &objects);
    let input = file.len();
    let output = within_10s("the chain", move || extreme(&file));
    assert!(!contains(&output.bytes, b"SCRIPT"));
    assert!(output.bytes.len() < 4 * input, "{}", output.bytes.len());
}

fn in_many_orders(file: &[u8]) -> Vec<Output> {
    (0..20).map(|_| extreme(file)).collect()
}

#[test]
fn a_joined_action_is_read_again_by_a_later_chain() {
    for (catalog, others, uris) in [
        (
            "/OpenAction 24 0 R",
            vec![
                (21, "<< /S /URI /URI (a) /Next 22 0 R >>"),
                (
                    22,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [<< /S /URI /URI (b) >> << /S /URI /URI (c) >>] >>",
                ),
                (23, "<< /S /URI /URI (d) >>"),
                (
                    24,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [21 0 R 23 0 R] >>",
                ),
            ],
            vec!["a", "b", "c", "d"],
        ),
        (
            "/OpenAction 24 0 R",
            vec![
                (21, "<< /S /URI /URI (p) /Next 22 0 R >>"),
                (
                    22,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [25 0 R 26 0 R] >>",
                ),
                (23, "<< /S /URI /URI (c) >>"),
                (
                    24,
                    "<< /S /JavaScript /JS (SCRIPT) /Next [21 0 R 23 0 R] >>",
                ),
                (25, "<< /S /URI /URI (a) >>"),
                (26, "<< /S /URI /URI (b) >>"),
            ],
            vec!["p", "a", "b", "c"],
        ),
    ] {
        for output in in_many_orders(&document(catalog, "", &owned(&others))) {
            assert_not_in_file(&output.bytes, b"SCRIPT");
            let action = output.dict(1).get(b"OpenAction").unwrap().clone();
            assert_eq!(output.uris(&action), uris);
            assert_eq!(output.stats.metadata_items_stripped, 2);
        }
    }
}

#[test]
fn a_script_is_counted_once_whichever_object_comes_first() {
    let nested = "<< /S /URI /URI (b) /Next << /S /JavaScript /JS (SCRIPT) >> >>";
    let shared =
        format!("<< /S /URI /URI (a) /Next << /S /JavaScript /JS (SCRIPT) /Next {nested} >> >>");
    for (first, successors, removed) in [
        ("<< /S /URI /URI (a) >>", format!("[21 0 R {nested}]"), 2),
        (&shared, "[21 0 R 22 0 R]".to_string(), 3),
    ] {
        let script = format!("<< /S /JavaScript /JS (SCRIPT) /Next {successors} >>");
        let objects = owned(&[(20, &script), (21, first), (22, "<< /S /URI /URI (c) >>")]);
        for output in in_many_orders(&document("/OpenAction 20 0 R", "", &objects)) {
            assert_not_in_file(&output.bytes, b"SCRIPT");
            assert_eq!(output.stats.metadata_items_stripped, removed);
        }
    }
}

#[test]
fn a_script_behind_a_removed_script_leaves_an_indirect_group() {
    let script = "<< /S /JavaScript /JS (ONE) /Next << /S /URI /URI (a) /Next << /S /JavaScript /JS (SCRIPT) >> >> >>";
    for (catalog, group) in [
        (
            "/AcroForm << /Fields [<< /T (f) /AA 21 0 R >>] >>",
            "<< /E 20 0 R >>",
        ),
        (
            "/OpenAction << /S /URI /URI (first) /Next 21 0 R >>",
            "[20 0 R]",
        ),
    ] {
        let objects = owned(&[(20, script), (21, group)]);
        for output in in_many_orders(&document(catalog, "", &objects)) {
            assert_not_in_file(&output.bytes, b"SCRIPT");
            let kept = match output.object(21) {
                PdfObject::Dict(group) => group.get(b"E").unwrap().clone(),
                group => group,
            };
            assert_eq!(output.uris(&kept), ["a"]);
            assert_eq!(output.stats.metadata_items_stripped, 2);
        }
    }
}

#[test]
fn a_script_behind_a_chain_of_references_is_removed() {
    const REFERENCES: u32 = 5_000;
    for (page, end) in [
        (
            "/Annots [<< /Subtype /Widget /AA 100 0 R >>]",
            "<< /E 20 0 R >>",
        ),
        ("/Annots [<< /Subtype /Link /A 100 0 R >>]", SCRIPT),
        ("/Annots [<< /Subtype /Link /A 100 0 R >>]", "100 0 R"),
    ] {
        let mut objects = owned(&[(20, SCRIPT), (100 + REFERENCES, end)]);
        objects.extend((100..100 + REFERENCES).map(|n| (n, format!("{} 0 R", n + 1))));
        let file = document("", page, &objects);
        let output = within_10s("the references", move || extreme(&file));
        assert_not_in_file(&output.bytes, b"SCRIPT");
    }
}

#[test]
fn a_dictionary_that_is_its_own_additional_actions_loses_its_scripts() {
    let objects = owned(&[
        (20, SCRIPT),
        (21, "<< /Subtype /Widget /AA 21 0 R /E 20 0 R /A 20 0 R >>"),
    ]);
    let output = extreme(&document("", "/Annots [21 0 R]", &objects));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert_eq!(output.dict(21).get_name(b"Subtype"), Some(&b"Widget"[..]));
}

#[test]
fn a_list_used_for_files_and_for_actions_loses_both() {
    let mut objects = invoice().to_vec();
    objects.extend(owned(&[
        (20, SCRIPT),
        (21, "[10 0 R 20 0 R << /S /URI /URI (b) >>]"),
    ]));
    let catalog = "/OpenAction << /S /URI /URI (a) /Next 21 0 R >>";
    for output in in_many_orders(&document(catalog, "/AF 21 0 R", &objects)) {
        assert_not_in_file(&output.bytes, b"SCRIPT");
        assert_not_in_file(&output.bytes, b"INVOICE");
        let action = output.dict(1).get(b"OpenAction").unwrap().clone();
        assert_eq!(output.uris(&action), ["a", "b"]);
    }
}

#[test]
fn a_presentation_step_loses_its_scripts() {
    let page = format!("/PresSteps << /Type /NavNode /NA {SCRIPT} /PA 20 0 R /Next 21 0 R >>");
    let objects = owned(&[
        (20, SCRIPT),
        (
            21,
            "<< /Type /NavNode /NA << /S /URI /URI (a) /Next 20 0 R >> /PA 20 0 R >>",
        ),
    ]);
    let output = extreme(&document("", &page, &objects));
    assert_not_in_file(&output.bytes, b"SCRIPT");
    assert_eq!(output.stats.metadata_items_stripped, 4);
    assert_eq!(output.dict(3).get_dict(b"PresSteps").unwrap().len(), 2);
    assert_eq!(output.uris(output.dict(21).get(b"NA").unwrap()), ["a"]);
}

#[test]
fn links_that_share_an_action_all_keep_it() {
    let fields = "24 0 R ".repeat(40);
    let form = format!("<< /S /SubmitForm /F (x) /URI (form) /Fields [{fields}] >>");
    for (next, uris) in [
        ("[22 0 R 23 0 R]", ["a", "b"]),
        ("21 0 R", ["a", "b"]),
        ("[25 0 R 23 0 R]", ["form", "b"]),
    ] {
        let link =
            format!("<< /Subtype /Link /A << /S /JavaScript /JS (SCRIPT) /Next {next} >> >>");
        let objects = owned(&[
            (
                21,
                "<< /S /JavaScript /JS (SCRIPT) /Next [22 0 R 23 0 R] >>",
            ),
            (22, "<< /S /URI /URI (a) >>"),
            (23, "<< /S /URI /URI (b) >>"),
            (24, "<< /FT /Tx /T (f) >>"),
            (25, &form),
        ]);
        let output = extreme(&document(
            "",
            &format!("/Annots [{}]", link.repeat(200)),
            &objects,
        ));
        assert_not_in_file(&output.bytes, b"SCRIPT");
        for link in output.dict(3).get_array(b"Annots").unwrap() {
            let action = link.as_dict().unwrap().get(b"A").unwrap();
            assert_eq!(output.uris(action), uris, "{next}");
        }
    }
}

#[test]
fn a_large_action_reached_from_every_link_is_not_copied_for_each() {
    const LINKS: usize = 2_000;
    let uri = "u".repeat(20_000);
    let large = format!("<< /S /URI /URI ({uri}) >>");
    let shared = format!("<< /S /JavaScript /JS (SCRIPT) /Next {large} >>");
    for link in [
        "<< /Subtype /Link /A << /S /JavaScript /JS (SCRIPT) /Next [22 0 R 23 0 R] >> >>",
        "<< /Subtype /Link /A 21 0 R >>",
    ] {
        let objects = owned(&[(21, &shared), (22, &large), (23, "<< /S /URI /URI (b) >>")]);
        let file = document("", &format!("/Annots [{}]", link.repeat(LINKS)), &objects);
        let input = file.len();
        let output = within_10s("the links", move || extreme(&file));
        assert_not_in_file(&output.bytes, b"SCRIPT");
        assert!(
            output.bytes.len() < 4 * input + (2 << 20),
            "{}",
            output.bytes.len()
        );
    }
}

#[test]
fn a_declaration_is_read_from_utf_16() {
    let packet = "<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?>\
                  <rdf:Description pdfaid:part='1' pdfaid:conformance='B' pdfuaid:part='1'/>";
    let big = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let little =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let marked = format!("\u{feff}{packet}");
    for bytes in [big(packet), big(&marked), little(packet), little(&marked)] {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let xmp = stream(
            "/Type /Metadata /Subtype /XML /Filter /ASCIIHexDecode",
            &hex,
        );
        let output = high(&document("/Metadata 12 0 R", "", &[(12, xmp)]));
        assert_eq!(output.preserved(), Some("PDF/A-1B, PDF/UA-1"));
        assert_eq!(output.catalog_has(&["Metadata"]), [true]);
    }
}

#[test]
fn a_declaration_is_read_from_a_packet_encoded_through_references() {
    let (_, packet) =
        xmp("<rdf:Description rdf:about=\"\" pdfaid:part=\"3\" pdfaid:conformance=\"B\"/>");
    let packet = &packet[packet.find("<?xpacket").unwrap()..packet.find("\nendstream").unwrap()];
    let hex: String = packet.bytes().map(|b| format!("{b:02x}")).collect();
    for filter in ["13 0 R", "[13 0 R]"] {
        let file = document(
            "/Metadata 12 0 R",
            "",
            &[
                (
                    12,
                    stream(&format!("/Type /Metadata /Filter {filter}"), &hex),
                ),
                (13, "/ASCIIHexDecode".to_string()),
            ],
        );
        let output = high(&file);
        assert_eq!(output.catalog_has(&["Metadata"]), [true], "{filter}");
        assert_eq!(output.preserved(), Some("PDF/A-3B"), "{filter}");
    }
}

#[test]
fn a_pdf_ua_document_keeps_the_files_of_its_structure_elements() {
    let catalog = format!("/Metadata 12 0 R /StructTreeRoot 13 0 R {EMBEDDED}");
    for (page, associated, page_keeps_it) in [
        ("/AF [10 0 R]", "[10 0 R]", false),
        ("/AF 15 0 R", "15 0 R", true),
        ("/AF 10 0 R", "10 0 R", false),
    ] {
        let page = format!("{page} /Annots [<< /Subtype /Text /P 3 0 R /AF [10 0 R] >>]");
        let mut objects = invoice().to_vec();
        objects.push(pdfua());
        objects.extend(owned(&[
            (13, "<< /Type /StructTreeRoot /K 14 0 R >>"),
            (14, &format!("<< /S /Formula /P 13 0 R /AF {associated} >>")),
            (15, "[10 0 R]"),
        ]));
        let extras_only = CompressOptions {
            strip_extras: true,
            ..CompressOptions::preset_low()
        };
        for options in [CompressOptions::preset_extreme(), extras_only] {
            for _ in 0..20 {
                let output = compress(&document(&catalog, &page, &objects), &options);
                assert_eq!(output.preserved(), Some("PDF/UA-1"));
                let page = output.dict(3);
                assert_eq!(page.contains_key(b"AF"), page_keeps_it);
                let note = &page.get_array(b"Annots").unwrap()[0];
                assert!(!note.as_dict().unwrap().contains_key(b"AF"));
                assert!(output.attachments().is_empty());
                let files = output.value(output.dict(14).get(b"AF").unwrap());
                let spec = match files.as_array() {
                    Some(files) => output.value(&files[0]),
                    None => files,
                };
                let file = spec.as_dict().unwrap().get_dict(b"EF").unwrap();
                let file = output.value(file.get(b"F").unwrap());
                let (dict, data) = file.as_stream().unwrap();
                assert_eq!(
                    output.doc.decode_stream(dict, data).unwrap(),
                    INVOICE.as_bytes()
                );
            }
        }
    }
}

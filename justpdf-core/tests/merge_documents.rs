#[path = "common/pdf.rs"]
mod numbered;

#[path = "common/exif.rs"]
mod exif;
#[path = "common/jpeg.rs"]
mod jpeg;
#[path = "common/png.rs"]
mod png;

use exif::orientation;
use jpeg::flat_jpeg;
use justpdf_core::page::collect_pages;
use justpdf_core::writer::{DocumentMerger, DocumentModifier, merge_documents};
use justpdf_core::{IndirectRef, JustPdfError, PdfDict, PdfDocument, PdfObject};

fn open(objects: &[(u32, String)]) -> PdfDocument {
    PdfDocument::from_bytes(numbered::pdf(objects)).unwrap()
}

fn merged(docs: &[&PdfDocument]) -> PdfDocument {
    PdfDocument::from_bytes(merge_documents(docs, false).unwrap()).unwrap()
}

fn with_root(root: &str, objects: &[(u32, &str)]) -> PdfDocument {
    let mut all = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, format!("<< /Type /Pages {root} >>")),
    ];
    all.extend(objects.iter().map(|(num, body)| (*num, body.to_string())));
    open(&all)
}

fn nested(count: u32, font: &str) -> Vec<(u32, String)> {
    let refs = |numbers: &mut dyn Iterator<Item = u32>| {
        numbers.map(|n| format!("{n} 0 R ")).collect::<String>()
    };
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!(
                "<< /Type /Pages /Count {count} /Kids [{}] >>",
                refs(&mut (3..7))
            ),
        ),
        (
            7,
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /{font} >>"),
        ),
        (
            8,
            format!(
                "<< /Type /XObject /Subtype /Image /Width 90 /Height 100 \
                 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 9000 >>\nstream\n{}\nendstream",
                "x".repeat(9000)
            ),
        ),
    ];
    for node in 0..4 {
        let kids = (0..count).filter(|page| page % 4 == node);
        objects.push((
            3 + node,
            format!(
                "<< /Type /Pages /Parent 2 0 R /Count {} /Kids [{}] /MediaBox [0 0 300 400] \
                 /Resources << /Font << /F1 7 0 R >> /XObject << /Im0 8 0 R >> >> >>",
                kids.clone().count(),
                refs(&mut kids.map(|page| 100 + page))
            ),
        ));
    }
    for page in 0..count {
        let text = "q 90 0 0 100 0 0 cm /Im0 Do Q";
        objects.push((
            100 + page,
            format!(
                "<< /Type /Page /Parent {} 0 R /Contents {} 0 R >>",
                3 + page % 4,
                1000 + page
            ),
        ));
        objects.push((
            1000 + page,
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
        ));
    }
    objects
}

fn page_dict(doc: &PdfDocument, index: usize) -> PdfDict {
    let pages = collect_pages(doc).unwrap();
    dict_at(doc, &PdfObject::Reference(pages[index].page_ref.clone()))
}

fn read(doc: &PdfDocument, object: &PdfObject) -> PdfObject {
    match object {
        PdfObject::Reference(r) => doc.resolve(r).unwrap(),
        direct => direct.clone(),
    }
}

fn dict_at(doc: &PdfDocument, object: &PdfObject) -> PdfDict {
    match read(doc, object) {
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict,
        other => panic!("not a dictionary: {other:?}"),
    }
}

fn follow(doc: &PdfDocument, from: &PdfDict, path: &[&str]) -> PdfDict {
    path.iter().fold(from.clone(), |dict, key| {
        dict_at(doc, dict.get(key.as_bytes()).unwrap())
    })
}

fn count_of(doc: &PdfDocument, key: &str, value: &str) -> usize {
    doc.object_refs()
        .filter(|r| match doc.resolve(r).unwrap() {
            PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => {
                dict.get_name(key.as_bytes()) == Some(value.as_bytes())
            }
            _ => false,
        })
        .count()
}

fn page_refs(doc: &PdfDocument) -> Vec<IndirectRef> {
    let pages = collect_pages(doc).unwrap();
    pages.into_iter().map(|page| page.page_ref).collect()
}

fn integers(values: &[i64]) -> PdfObject {
    PdfObject::Array(values.iter().copied().map(PdfObject::Integer).collect())
}

#[test]
fn what_pages_share_is_written_once_and_the_page_tree_is_not_copied() {
    let source = numbered::pdf(&nested(20, "Helvetica"));
    let doc = PdfDocument::from_bytes(source.clone()).unwrap();
    let bytes = merge_documents(&[&doc], false).unwrap();
    assert!(
        bytes.len() < source.len() * 5 / 4,
        "{} bytes from {}",
        bytes.len(),
        source.len()
    );

    let merged = PdfDocument::from_bytes(bytes).unwrap();
    assert_eq!(count_of(&merged, "Type", "Pages"), 1);
    assert_eq!(count_of(&merged, "Type", "Page"), 20);
    assert_eq!(count_of(&merged, "Type", "Font"), 1);
    assert_eq!(count_of(&merged, "Subtype", "Image"), 1);
}

#[test]
fn a_merged_page_holds_the_values_it_inherited() {
    let merged = merged(&[&open(&nested(20, "Helvetica"))]);
    for index in 0..20 {
        let page = page_dict(&merged, index);
        assert_eq!(page.get(b"MediaBox"), Some(&integers(&[0, 0, 300, 400])));
        let resources = follow(&merged, &page, &["Resources"]);
        let font = follow(&merged, &resources, &["Font", "F1"]);
        assert_eq!(font.get_name(b"BaseFont"), Some(&b"Helvetica"[..]));
        let image = follow(&merged, &resources, &["XObject", "Im0"]);
        assert_eq!(image.get_i64(b"Height"), Some(100));
    }
}

#[test]
fn each_document_keeps_its_own_shared_objects() {
    let docs = ["Helvetica", "Courier"].map(|font| open(&nested(8, font)));
    let merged = merged(&[&docs[0], &docs[1]]);

    assert_eq!(count_of(&merged, "Type", "Pages"), 1);
    assert_eq!(count_of(&merged, "Type", "Font"), 2);
    assert_eq!(count_of(&merged, "Subtype", "Image"), 2);
    let fonts: Vec<_> = (0..16)
        .map(|index| {
            let page = page_dict(&merged, index);
            let font = follow(&merged, &page, &["Resources", "Font", "F1"]);
            font.get_name(b"BaseFont").unwrap().to_vec()
        })
        .collect();
    assert_eq!(fonts[..8], vec![b"Helvetica".to_vec(); 8]);
    assert_eq!(fonts[8..], vec![b"Courier".to_vec(); 8]);
}

#[test]
fn an_inherited_resource_dictionary_is_written_once() {
    let merged = merged(&[&open(&nested(20, "Helvetica"))]);
    let named: std::collections::HashSet<_> = (0..20)
        .map(|index| {
            let page = page_dict(&merged, index);
            page.get_ref(b"Resources").unwrap().clone()
        })
        .collect();
    assert_eq!(named.len(), 4);
}

#[test]
fn a_merged_page_has_the_keys_that_define_it_and_no_other() {
    let doc = with_root(
        "/Kids [3 0 R 4 0 R] /Count 2",
        &[
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << >> \
                 /MediaBox [0 0 90 90] /CropBox [1 1 80 80] /BleedBox [2 2 70 70] \
                 /TrimBox [3 3 60 60] /ArtBox [4 4 50 50] /Rotate 90 /UserUnit 2 /Annots [] \
                 /StructParents 0 /B [6 0 R] /Tabs /S /Metadata 6 0 R /PieceInfo << >> >>",
            ),
            (4, "<< /Type /Page /Parent 2 0 R >>"),
            (5, "<< /Length 1 >>\nstream\nn\nendstream"),
            (6, "<< /Kept false >>"),
        ],
    );
    let merged = merged(&[&doc]);

    let page = page_dict(&merged, 0);
    let keys: Vec<_> = page
        .keys()
        .map(|key| String::from_utf8(key.clone()).unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "Annots",
            "ArtBox",
            "BleedBox",
            "Contents",
            "CropBox",
            "MediaBox",
            "Parent",
            "Resources",
            "Rotate",
            "TrimBox",
            "Type",
            "UserUnit"
        ]
    );
    assert_eq!(page.get(b"ArtBox"), Some(&integers(&[4, 4, 50, 50])));
    assert_eq!(page.get_i64(b"UserUnit"), Some(2));
    assert!(merged.object_refs().all(|r| {
        let object = merged.resolve(&r).unwrap();
        object
            .as_dict()
            .is_none_or(|dict| !dict.contains_key(b"Kept"))
    }));

    let bare = page_dict(&merged, 1);
    assert_eq!(bare.keys().collect::<Vec<_>>(), [&b"Parent"[..], b"Type"]);
}

#[test]
fn only_inheritable_keys_are_inherited_and_the_nearest_value_wins() {
    let doc = with_root(
        "/Kids [3 0 R] /Count 2 /MediaBox [0 0 10 10] /CropBox 7 0 R /Rotate 90 \
         /UserUnit 3 /TrimBox [0 0 5 5] /Annots [8 0 R]",
        &[
            (
                3,
                "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R 5 0 R] /Count 2 \
                 /MediaBox [0 0 20 20] /CropBox null >>",
            ),
            (4, "<< /Type /Page /MediaBox null >>"),
            (5, "<< /Type /Page /MediaBox [0 0 30 30] /Rotate 0 >>"),
            (7, "[0 0 8 8]"),
            (8, "<< /Type /Annot >>"),
        ],
    );
    let merged = merged(&[&doc]);

    let [first, second] = [0, 1].map(|index| page_dict(&merged, index));
    assert_eq!(first.get(b"MediaBox"), Some(&integers(&[0, 0, 20, 20])));
    assert_eq!(second.get(b"MediaBox"), Some(&integers(&[0, 0, 30, 30])));
    assert_eq!(first.get_i64(b"Rotate"), Some(90));
    assert_eq!(second.get_i64(b"Rotate"), Some(0));
    for page in [&first, &second] {
        let crop = read(&merged, page.get(b"CropBox").unwrap());
        assert_eq!(crop, integers(&[0, 0, 8, 8]));
        for key in ["UserUnit", "TrimBox", "Annots"] {
            assert!(!page.contains_key(key.as_bytes()), "/{key} was inherited");
        }
    }
}

#[test]
fn an_inherited_value_of_any_length_does_not_grow_with_the_pages() {
    let long = "0 ".repeat(5_000);
    let kids: String = (3..53).map(|page| format!("{page} 0 R ")).collect();
    let root = format!(
        "/Count 50 /Kids [{kids}] /MediaBox [0 0 300 400 {long}] /CropBox [1 1 80 80 {long}] \
         /Rotate [{long}] /Resources [{long}]"
    );
    let pages: Vec<_> = (3..53).map(|page| (page, "<< /Type /Page >>")).collect();
    let bytes = merge_documents(&[&with_root(&root, &pages)], false).unwrap();
    assert!(bytes.len() < 4 * long.len(), "{} bytes", bytes.len());

    let merged = PdfDocument::from_bytes(bytes).unwrap();
    let page = page_dict(&merged, 49);
    assert_eq!(page.get(b"MediaBox"), Some(&integers(&[0, 0, 300, 400])));
    assert_eq!(page.get(b"CropBox"), Some(&integers(&[1, 1, 80, 80])));
}

#[test]
fn a_node_value_that_is_no_box_or_angle_does_not_hide_the_one_above() {
    let doc = with_root(
        "/Kids [3 0 R] /Count 1 /MediaBox [0 0 10 10] /Rotate 90",
        &[
            (
                3,
                "<< /Type /Pages /Parent 2 0 R /Kids [4 0 R] /Count 1 \
                 /MediaBox [0 0] /Rotate /Right >>",
            ),
            (4, "<< /Type /Page /Parent 3 0 R >>"),
        ],
    );
    let page = page_dict(&merged(&[&doc]), 0);
    assert_eq!(page.get(b"MediaBox"), Some(&integers(&[0, 0, 10, 10])));
    assert_eq!(page.get_i64(b"Rotate"), Some(90));
}

#[test]
fn annotations_lead_to_the_merged_pages() {
    let doc = with_root(
        "/Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 90 90]",
        &[
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Annots [5 0 R 6 0 R 7 0 R] >>",
            ),
            (4, "<< /Type /Page /Parent 2 0 R /Annots 9 0 R >>"),
            (
                5,
                "<< /Type /Annot /Subtype /Link /P 3 0 R /Dest [4 0 R /Fit] >>",
            ),
            (
                6,
                "<< /Type /Annot /Subtype /Link /P 3 0 R /A << /S /GoTo /D [4 0 R /Fit] >> >>",
            ),
            (
                7,
                "<< /Type /Annot /Subtype /Widget /P 3 0 R /Parent 8 0 R >>",
            ),
            (
                8,
                "<< /FT /Tx /T (name) /V (filled) /Kids [7 0 R 10 0 R] >>",
            ),
            (9, "[10 0 R]"),
            (
                10,
                "<< /Type /Annot /Subtype /Widget /P 4 0 R /Parent 8 0 R >>",
            ),
        ],
    );
    let merged = merged(&[&doc]);
    assert_eq!(count_of(&merged, "Type", "Page"), 2);
    assert_eq!(count_of(&merged, "Type", "Pages"), 1);
    assert_eq!(count_of(&merged, "FT", "Tx"), 1);

    let refs = page_refs(&merged);
    let annots = [0, 1].map(|index| {
        let page = page_dict(&merged, index);
        let PdfObject::Array(annots) = read(&merged, page.get(b"Annots").unwrap()) else {
            panic!("/Annots is not an array");
        };
        annots
    });
    let [link, action, widget] = [0, 1, 2].map(|i| dict_at(&merged, &annots[0][i]));
    let other = dict_at(&merged, &annots[1][0]);
    for annot in [&link, &action, &widget] {
        assert_eq!(annot.get_ref(b"P"), Some(&refs[0]));
    }
    assert_eq!(other.get_ref(b"P"), Some(&refs[1]));
    let second = PdfObject::Reference(refs[1].clone());
    assert_eq!(link.get_array(b"Dest").unwrap()[0], second);
    let action = follow(&merged, &action, &["A"]);
    assert_eq!(action.get_array(b"D").unwrap()[0], second);

    let field = follow(&merged, &widget, &["Parent"]);
    assert_eq!(field.get_string(b"V"), Some(&b"filled"[..]));
    assert_eq!(
        field.get_array(b"Kids"),
        Some(&[annots[0][2].clone(), annots[1][0].clone()][..])
    );
}

#[test]
fn a_reference_to_a_page_that_is_not_merged_is_null() {
    let doc = with_root(
        "/Kids [3 0 R] /Count 1",
        &[
            (
                3,
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Annots [\
                 << /Subtype /Link /Dest [4 0 R /Fit] >> \
                 << /Subtype /Link /Dest [5 0 R /Fit] >> \
                 << /Subtype /Link /Dest [2 0 R /Fit] >>] >>",
            ),
            (4, "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>"),
            (5, "<< /MediaBox [0 0 9 9] /Contents 6 0 R >>"),
            (6, "<< /Length 6 >>\nstream\nHidden\nendstream"),
        ],
    );
    let bytes = merge_documents(&[&doc], false).unwrap();
    assert!(!bytes.windows(6).any(|w| w == b"Hidden"));

    let merged = PdfDocument::from_bytes(bytes).unwrap();
    assert_eq!(count_of(&merged, "Type", "Pages"), 1);
    let page = page_dict(&merged, 0);
    let annots = page.get_array(b"Annots").unwrap();
    assert_eq!(annots.len(), 3);
    for link in annots {
        let dest = link.as_dict().unwrap().get_array(b"Dest").unwrap();
        assert_eq!(read(&merged, &dest[0]), PdfObject::Null);
        assert_eq!(dest[1], PdfObject::Name(b"Fit".to_vec()));
    }
}

#[test]
fn a_page_listed_twice_is_two_pages() {
    let doc = with_root(
        "/Kids [3 0 R 3 0 R] /Count 2 /MediaBox [0 0 90 90]",
        &[
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R] >>",
            ),
            (4, "<< /Length 1 >>\nstream\nn\nendstream"),
            (5, "<< /Type /Annot /Subtype /Link /P 3 0 R >>"),
        ],
    );
    let merged = merged(&[&doc]);

    let refs = page_refs(&merged);
    assert_eq!(refs.len(), 2);
    assert_ne!(refs[0], refs[1]);
    let [first, second] = [0, 1].map(|index| page_dict(&merged, index));
    assert_eq!(first, second);
    let annot = dict_at(&merged, &first.get_array(b"Annots").unwrap()[0]);
    assert_eq!(annot.get_ref(b"P"), Some(&refs[0]));
}

fn certified(name: &str) -> PdfDocument {
    open(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm 6 0 R /Outlines 7 0 R /PageLabels 8 0 R >>"
                .to_string(),
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90] >>".to_string(),
        ),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>".to_string(),
        ),
        (
            4,
            format!("<< /Type /Annot /Subtype /Widget /FT /Sig /T ({name}) /P 3 0 R /V 5 0 R >>"),
        ),
        (
            5,
            "<< /Type /Sig /Reference [<< /TransformMethod /DocMDP /Data 1 0 R >>] >>".to_string(),
        ),
        (6, "<< /Fields [4 0 R] /DA (CatalogOnly) >>".to_string()),
        (7, "<< /Type /Outlines /Title (CatalogOnly) >>".to_string()),
        (8, "<< /Nums [0 << /P (CatalogOnly) >>] >>".to_string()),
    ])
}

fn assert_no_signature(merged: &PdfDocument) {
    for r in merged.object_refs() {
        if let PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } = merged.resolve(&r).unwrap()
        {
            for key in ["FT", "Type"] {
                assert_ne!(dict.get_name(key.as_bytes()), Some(&b"Sig"[..]), "{dict:?}");
            }
            assert!(!dict.contains_key(b"ByteRange"), "{dict:?}");
        }
    }
}

#[test]
fn a_signature_is_merged_neither_as_a_widget_nor_as_a_value() {
    let docs = ["first", "second"].map(certified);
    let bytes = merge_documents(&[&docs[0], &docs[1]], false).unwrap();
    assert!(!bytes.windows(11).any(|w| w == b"CatalogOnly"));

    let merged = PdfDocument::from_bytes(bytes).unwrap();
    assert_no_signature(&merged);
    assert_eq!(count_of(&merged, "Type", "Catalog"), 1);
    for index in 0..2 {
        assert!(!page_dict(&merged, index).contains_key(b"Annots"));
    }
}

#[test]
fn a_signature_field_is_told_by_what_it_inherits_and_the_fields_beside_it_stay() {
    let widget = "/Type /Annot /Subtype /Widget /Rect [0 0 9 9]";
    let doc = with_root(
        "/Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90]",
        &[
            (3, "<< /Type /Page /Parent 2 0 R /Annots 12 0 R >>"),
            (4, "<< /T (form) /Kids [5 0 R 6 0 R] >>"),
            (
                5,
                &format!("<< {widget} /FT /Tx /T (name) /Parent 4 0 R >>"),
            ),
            (
                6,
                "<< /FT 11 0 R /T (sign) /Parent 4 0 R /V 9 0 R /Kids [7 0 R 8 0 R] >>",
            ),
            (7, &format!("<< {widget} /Parent 6 0 R >>")),
            (8, &format!("<< {widget} /Parent 10 0 R >>")),
            (9, "<< /Filter /Adobe.PPKLite /ByteRange [0 0 0 0] >>"),
            (10, "<< /T (nested) /Parent 6 0 R /Kids [8 0 R] >>"),
            (11, "/Sig"),
            (
                12,
                &format!("[7 0 R 5 0 R << {widget} /Parent 10 0 R >> 8 0 R 13 0 R]"),
            ),
            (
                13,
                "<< /Type /Annot /Subtype /Link /A << /S /Hide /T 7 0 R >> >>",
            ),
        ],
    );
    let merged = merged(&[&doc]);

    assert_no_signature(&merged);
    let page = page_dict(&merged, 0);
    let annots = page.get_array(b"Annots").unwrap();
    assert_eq!(annots.len(), 2);
    let text = dict_at(&merged, &annots[0]);
    assert_eq!(text.get_string(b"T"), Some(&b"name"[..]));
    let form = follow(&merged, &text, &["Parent"]);
    assert_eq!(form.get_string(b"T"), Some(&b"form"[..]));
    let kids = form.get_array(b"Kids").unwrap();
    assert_eq!(kids[0], annots[0]);
    assert_eq!(read(&merged, &kids[1]), PdfObject::Null);
    let action = follow(&merged, &dict_at(&merged, &annots[1]), &["A"]);
    assert_eq!(read(&merged, action.get(b"T").unwrap()), PdfObject::Null);
}

#[test]
fn a_signature_field_is_found_however_deep_it_is_and_where_its_parents_loop() {
    let widget = "/Type /Annot /Subtype /Widget /Rect [0 0 9 9]";
    let page = "<< /Type /Page /Annots [1000 0 R 1001 0 R] >>".to_string();
    let mut objects = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90] >>".to_string(),
        ),
        (3, page),
        (4, "<< /FT /Sig /T (top) >>".to_string()),
    ];
    objects.extend((5..1000).map(|num| (num, format!("<< /Parent {} 0 R >>", num - 1))));
    objects.push((1000, format!("<< {widget} /Parent 999 0 R >>")));
    objects.push((1001, format!("<< {widget} /T (loop) /Parent 1002 0 R >>")));
    objects.push((1002, "<< /Parent 1001 0 R >>".to_string()));
    let merged = merged(&[&open(&objects)]);
    let page = page_dict(&merged, 0);
    let annots = page.get_array(b"Annots").unwrap();
    assert_eq!(annots.len(), 1);
    let kept = dict_at(&merged, &annots[0]);
    assert_eq!(kept.get_string(b"T"), Some(&b"loop"[..]));
}

#[test]
fn pages_with_a_drawn_signature_share_what_their_sources_share() {
    const PAGES: u32 = 50;
    let fonts: String = (0..500).map(|n| format!("/Font{n} 4 0 R ")).collect();
    let fonts = format!("<< /Font << {fonts} >> /XObject << /Flat0 4 0 R >> >>");
    let content = format!("({}) Tj", noise(5_000));
    let stream = |dict: &str, data: &str| {
        let length = data.len();
        format!("<< {dict} /Length {length} >>\nstream\n{data}\nendstream")
    };
    let numbers = (0..PAGES).map(|page| 10 + 2 * page);
    let kids: String = numbers.clone().map(|n| format!("{n} 0 R ")).collect();
    let signed = |resources: &str, own: &str| {
        let root = format!("/Kids [{kids}] /Count {PAGES} /MediaBox [0 0 90 90] {resources}");
        let mut objects = vec![
            (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
            (2, format!("<< /Type /Pages {root} >>")),
            (3, stream("", &content)),
            (4, "<< /Type /Font >>".to_string()),
            (5, stream("/Subtype /Form /BBox [0 0 9 9]", "")),
            (6, fonts.clone()),
        ];
        for n in numbers.clone() {
            let widget = n + 1;
            objects.push((
                n,
                format!(
                    "<< /Type /Page /Parent 2 0 R /Contents 3 0 R /Annots [{widget} 0 R] {own} >>"
                ),
            ));
            objects.push((
                widget,
                "<< /Subtype /Widget /FT /Sig /Rect [0 0 9 9] /AP << /N 5 0 R >> >>".to_string(),
            ));
        }
        open(&objects)
    };
    for (case, resources, own) in [
        ("inherited value", &*format!("/Resources {fonts}"), ""),
        ("inherited reference", "/Resources 6 0 R", ""),
        ("reference of each page", "", "/Resources 6 0 R"),
    ] {
        let source = signed(resources, own);
        let bytes = merge_documents(&[&source], false).unwrap();
        let most = fonts.len() + content.len() + 400 * PAGES as usize;
        assert!(bytes.len() < most, "{case}: {} bytes", bytes.len());

        let merged = PdfDocument::from_bytes(bytes).unwrap();
        let mut names = Vec::new();
        for index in 0..PAGES as usize {
            let page = page_dict(&merged, index);
            let PdfObject::Stream { dict, data } = read(
                &merged,
                page.get_array(b"Contents").unwrap().last().unwrap(),
            ) else {
                panic!("no drawn content");
            };
            let drawn = String::from_utf8(merged.decode_stream(&dict, &data).unwrap()).unwrap();
            let name = drawn
                .split(['/', ' ', '\n'])
                .find(|word| word.starts_with("Flat"));
            let name = name.unwrap().to_string();
            let form = follow(&merged, &page, &["Resources", "XObject", &name]);
            assert_eq!(form.get_name(b"Subtype"), Some(&b"Form"[..]));
            let first = follow(&merged, &page, &["Resources", "XObject", "Flat0"]);
            assert_eq!(first.get_name(b"Type"), Some(&b"Font"[..]));
            names.push(name);
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PAGES as usize, "{case}");
    }
}

#[test]
fn a_merge_writes_the_same_bytes_each_time() {
    let kids: String = (10..26).map(|n| format!("{n} 0 R ")).collect();
    let pages: Vec<_> = (10..26)
        .map(|n| {
            let page = format!(
                "<< /Type /Page /Annots [4 0 R] /Contents {} 0 R \
                 /Resources << /Font << /F{n} 5 0 R >> >> >>",
                7 + n % 2
            );
            (n, page)
        })
        .collect();
    let mut objects = vec![
        (
            4,
            "<< /Subtype /Widget /FT /Sig /Rect [0 0 9 9] /AP << /N 6 0 R >> >>",
        ),
        (5, "<< /Type /Font >>"),
        (
            6,
            "<< /Subtype /Form /BBox [0 0 9 9] /Length 0 >>\nstream\n\nendstream",
        ),
        (7, "<< /Length 6 >>\nstream\n/S7 gs\nendstream"),
        (8, "<< /Length 6 >>\nstream\n/S8 gs\nendstream"),
    ];
    objects.extend(pages.iter().map(|(n, page)| (*n, page.as_str())));
    let doc = with_root(&format!("/Kids [{kids}] /Count 16"), &objects);
    let merge = || merge_documents(&[&doc], false).unwrap();
    let first = merge();
    assert!(merge() == first);
    let merged = PdfDocument::from_bytes(first).unwrap();
    for index in 0..16 {
        let page = page_dict(&merged, index);
        let font = format!("F{}", 10 + index);
        follow(&merged, &page, &["Resources", "Font", &font]);
        follow(&merged, &page, &["Resources", "XObject", "Flat0"]);
        let content = read(&merged, &page.get_array(b"Contents").unwrap()[0]);
        let PdfObject::Stream { dict, data } = content else {
            panic!("no content");
        };
        let content = merged.decode_stream(&dict, &data).unwrap();
        assert_eq!(
            content,
            format!("q\n/S{} gs\nQ\n", 7 + index % 2).as_bytes()
        );
    }
}

fn noise(length: u32) -> String {
    (0..length)
        .scan(1_u32, |state, _| {
            *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            Some(char::from(b'a' + (*state >> 16) as u8 % 26))
        })
        .collect()
}

#[test]
fn a_signature_value_of_a_widget_without_a_field_type_is_not_merged() {
    for value_type in ["Sig", "DocTimeStamp"] {
        let doc = with_root(
            "/Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90]",
            &[
                (
                    3,
                    "<< /Type /Page /Annots [<< /Subtype /Widget /V 4 0 R >>] >>",
                ),
                (
                    4,
                    &format!("<< /Type /{value_type} /ByteRange [0 0 0 0] >>"),
                ),
            ],
        );
        assert_no_signature(&merged(&[&doc]));
    }
}

#[test]
fn a_source_catalog_without_a_type_is_not_merged() {
    let doc = open(&[
        (1, "<< /Pages 2 0 R /Outlines 4 0 R >>".to_string()),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90] >>".to_string(),
        ),
        (
            3,
            "<< /Type /Page /Annots [<< /Data 1 0 R >>] >>".to_string(),
        ),
        (4, "<< /Title (Old) >>".to_string()),
    ]);
    let bytes = merge_documents(&[&doc], false).unwrap();
    assert!(!bytes.windows(5).any(|w| w == b"(Old)"));
}

#[test]
fn a_catalog_that_is_not_the_root_is_not_merged() {
    let doc = with_root(
        "/Kids [3 0 R] /Count 1",
        &[
            (3, "<< /Type /Page /Annots [<< /Data 4 0 R >>] >>"),
            (4, "<< /Type /Catalog /Outlines 5 0 R >>"),
            (5, "<< /Title (Old) >>"),
        ],
    );
    let merged = merged(&[&doc]);
    assert_eq!(count_of(&merged, "Type", "Catalog"), 1);
    let page = page_dict(&merged, 0);
    let annot = dict_at(&merged, &page.get_array(b"Annots").unwrap()[0]);
    assert_eq!(read(&merged, annot.get(b"Data").unwrap()), PdfObject::Null);
}

fn text_page(text: &str) -> PdfDocument {
    let content = format!("BT /F1 12 Tf 10 10 Td ({text}) Tj ET");
    with_root(
        "/Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90]",
        &[
            (
                3,
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R \
                 /Resources << /Font << /F1 5 0 R >> >> >>",
            ),
            (
                4,
                &format!(
                    "<< /Length {} >>\nstream\n{content}\nendstream",
                    content.len()
                ),
            ),
            (5, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"),
        ],
    )
}

fn locked(text: &str) -> PdfDocument {
    use justpdf_core::crypto::{EncryptionConfig, EncryptionMethod, Permissions};
    let mut modifier = DocumentModifier::from_document(&text_page(text)).unwrap();
    modifier.set_encryption(EncryptionConfig {
        user_password: b"user".to_vec(),
        owner_password: b"owner".to_vec(),
        permissions: Permissions::allow_all(),
        method: EncryptionMethod::AES256,
        encrypt_metadata: true,
    });
    PdfDocument::from_bytes(modifier.build().unwrap()).unwrap()
}

fn page_texts(doc: &PdfDocument) -> Vec<String> {
    let pages = collect_pages(doc).unwrap();
    let text = |page| justpdf_core::text::extract_page_text_string(doc, page).unwrap();
    pages.iter().map(|p| text(p).trim().to_string()).collect()
}

fn append_only() -> PdfDocument {
    open(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /SigFlags 3 >> >>".to_string(),
        ),
        (
            2,
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90] >>".to_string(),
        ),
        (3, "<< /Type /Page /Parent 2 0 R >>".to_string()),
    ])
}

fn caused_by(error: JustPdfError) -> (usize, JustPdfError) {
    match error {
        JustPdfError::MergeInput { index, source } => (index, *source),
        other => panic!("names no input: {other:?}"),
    }
}

#[test]
fn merging_nothing_is_an_error() {
    assert!(matches!(
        merge_documents(&[], false),
        Err(JustPdfError::EmptyMerge)
    ));
    let no_pages = with_root("/Kids [] /Count 0", &[]);
    assert!(matches!(
        merge_documents(&[&no_pages], false),
        Err(JustPdfError::EmptyMerge)
    ));
}

#[test]
fn a_locked_document_is_named_by_its_position_and_can_be_added_once_unlocked() {
    let mut secret = locked("Secret");
    let mut merger = DocumentMerger::new();
    merger.add_document(&text_page("First")).unwrap();

    let (index, cause) = caused_by(merger.add_document(&secret).unwrap_err());
    assert_eq!(index, 1);
    assert!(matches!(cause, JustPdfError::EncryptedDocument));

    secret.authenticate(b"user").unwrap();
    merger.add_document(&secret).unwrap();
    merger.add_document(&text_page("Last")).unwrap();
    let merged = PdfDocument::from_bytes(merger.build(false).unwrap()).unwrap();
    assert!(!merged.is_encrypted());
    assert_eq!(page_texts(&merged), ["First", "Secret", "Last"]);
}

#[test]
fn a_document_that_fails_part_way_leaves_nothing_in_the_merger() {
    let broken = with_root(
        "/Kids [3 0 R] /Count 1 /MediaBox [0 0 90 90]",
        &[
            (
                3,
                "<< /Type /Page /Annots [<< /Kept 4 0 R >> << /Lost 9 0 R >>] >>",
            ),
            (4, "<< /Marker true >>"),
            (9, "<< /Unfinished"),
        ],
    );
    let plain = text_page("Plain");
    let mut merger = DocumentMerger::new();
    let (index, _) = caused_by(merger.add_document(&broken).unwrap_err());
    assert_eq!(index, 0);
    merger.add_document(&plain).unwrap();
    assert_eq!(
        merger.build(false).unwrap(),
        merge_documents(&[&plain], false).unwrap()
    );
}

#[test]
fn an_append_only_document_is_merged_only_by_an_opt_in() {
    let mut merger = DocumentMerger::new();
    merger.add_document(&text_page("First")).unwrap();
    merger.add_document(&append_only()).unwrap();
    merger.add_document(&append_only()).unwrap();

    let (index, cause) = caused_by(merger.build(false).unwrap_err());
    assert_eq!(index, 1);
    assert!(matches!(cause, JustPdfError::SignedDocument));

    let merged = PdfDocument::from_bytes(merger.build(true).unwrap()).unwrap();
    assert_eq!(collect_pages(&merged).unwrap().len(), 3);
}

fn gray_jpeg(columns: usize, rows: usize, segments: &[u8]) -> Vec<u8> {
    flat_jpeg(0xC0, columns, &vec![&[90][..]; columns * rows], segments)
}

#[test]
fn photos_and_documents_are_merged_in_the_order_they_are_added() {
    let mut secret = locked("Secret");
    secret.authenticate(b"user").unwrap();
    let photo = gray_jpeg(2, 1, &orientation(6));
    let mut merger = DocumentMerger::new();
    merger.add_document(&text_page("First")).unwrap();
    merger.add_image(&photo).unwrap();
    merger.add_document(&secret).unwrap();
    let bytes = merger.build(false).unwrap();

    assert!(bytes.windows(photo.len()).any(|w| w == photo));
    let merged = PdfDocument::from_bytes(bytes).unwrap();
    assert!(!merged.is_encrypted());
    assert_eq!(page_texts(&merged), ["First", "", "Secret"]);
}

#[test]
fn a_photo_page_has_the_proportions_of_the_photo_as_large_as_a4_holds() {
    const SHORT: f64 = 595.2756;
    const LONG: f64 = 841.8898;
    let turned = orientation(6);
    let narrow = png::png((1, 4), (8, 0), false, &[], &[0, 9].repeat(4));
    for (photo, width, height) in [
        (gray_jpeg(2, 1, &[]), LONG, LONG / 2.0),
        (gray_jpeg(1, 2, &[]), LONG / 2.0, LONG),
        (gray_jpeg(3, 4, &[]), SHORT, SHORT * 4.0 / 3.0),
        (gray_jpeg(4, 3, &[]), SHORT * 4.0 / 3.0, SHORT),
        (gray_jpeg(3, 3, &[]), SHORT, SHORT),
        (gray_jpeg(2, 1, &turned), LONG / 2.0, LONG),
        (gray_jpeg(3, 4, &turned), SHORT * 4.0 / 3.0, SHORT),
        (gray_jpeg(3, 4, &orientation(3)), SHORT, SHORT * 4.0 / 3.0),
        (narrow, LONG / 4.0, LONG),
    ] {
        let mut merger = DocumentMerger::new();
        merger.add_image(&photo).unwrap();
        let merged = PdfDocument::from_bytes(merger.build(false).unwrap()).unwrap();
        let page = collect_pages(&merged).unwrap()[0].media_box;
        let (got_width, got_height) = (page.urx - page.llx, page.ury - page.lly);
        assert!(
            (got_width - width).abs() < 0.001 && (got_height - height).abs() < 0.001,
            "{got_width} x {got_height} is not {width} x {height}"
        );
    }
}

#[test]
fn an_image_that_cannot_be_embedded_is_named_and_leaves_the_merger_usable() {
    let photo = gray_jpeg(1, 1, &[]);
    let mut merger = DocumentMerger::new();
    merger.add_image(&photo).unwrap();
    for data in [&b""[..], b"GIF89a", &photo[..photo.len() / 2]] {
        let (index, cause) = caused_by(merger.add_image(data).unwrap_err());
        assert_eq!(index, 1);
        assert!(matches!(cause, JustPdfError::InvalidImage { .. }));
    }
    merger.add_image(&photo).unwrap();
    let merged = PdfDocument::from_bytes(merger.build(false).unwrap()).unwrap();
    assert_eq!(collect_pages(&merged).unwrap().len(), 2);
}

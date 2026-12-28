#[path = "common/pdf.rs"]
mod numbered;

use justpdf_core::page::collect_pages;
use justpdf_core::writer::merge_documents;
use justpdf_core::{IndirectRef, PdfDict, PdfDocument, PdfObject};

fn open(objects: &[(u32, String)]) -> PdfDocument {
    PdfDocument::from_bytes(numbered::pdf(objects)).unwrap()
}

fn merged(docs: &[&PdfDocument]) -> PdfDocument {
    PdfDocument::from_bytes(merge_documents(docs).unwrap()).unwrap()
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
    let bytes = merge_documents(&[&doc]).unwrap();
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
    let bytes = merge_documents(&[&with_root(&root, &pages)]).unwrap();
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
    let bytes = merge_documents(&[&doc]).unwrap();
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

fn certified(catalog_type: &str, name: &str) -> PdfDocument {
    open(&[
        (
            1,
            format!(
                "<< {catalog_type} /Pages 2 0 R /AcroForm 6 0 R /Outlines 7 0 R /PageLabels 8 0 R >>"
            ),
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

fn assert_signed_pages_without_source_catalogs(docs: &[&PdfDocument], names: &[&str]) {
    let bytes = merge_documents(docs).unwrap();
    assert!(!bytes.windows(11).any(|w| w == b"CatalogOnly"));

    let merged = PdfDocument::from_bytes(bytes).unwrap();
    assert_eq!(count_of(&merged, "Type", "Catalog"), 1);
    let refs = page_refs(&merged);
    assert_eq!(refs.len(), names.len());
    for (index, name) in names.iter().enumerate() {
        let page = page_dict(&merged, index);
        let widget = dict_at(&merged, &page.get_array(b"Annots").unwrap()[0]);
        assert_eq!(widget.get_string(b"T"), Some(name.as_bytes()));
        assert_eq!(widget.get_ref(b"P"), Some(&refs[index]));
        let signature = follow(&merged, &widget, &["V"]);
        let reference = dict_at(&merged, &signature.get_array(b"Reference").unwrap()[0]);
        assert_eq!(reference.get_name(b"TransformMethod"), Some(&b"DocMDP"[..]));
        let data = reference.get(b"Data").unwrap();
        assert_eq!(read(&merged, data), PdfObject::Null);
    }
}

#[test]
fn a_certification_signature_is_merged_without_the_source_catalog() {
    let docs = ["first", "second"].map(|name| certified("/Type /Catalog", name));
    assert_signed_pages_without_source_catalogs(&[&docs[0], &docs[1]], &["first", "second"]);
}

#[test]
fn a_source_catalog_without_a_type_is_not_merged() {
    assert_signed_pages_without_source_catalogs(&[&certified("", "untyped")], &["untyped"]);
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

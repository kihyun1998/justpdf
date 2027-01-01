use crate::annot::placement::{PlacedForms, isolated_streams, shown_appearance};
use crate::error::Result;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::writer::encode::make_stream;
use crate::writer::modify::DocumentModifier;

use super::parse::parse_acroform;

/// Flatten all form fields: draw each widget's normal appearance into its
/// page's content (ISO 32000-2 §12.5.5), remove every widget annotation, and
/// remove the AcroForm. Objects are read from `modifier`, falling back to
/// `doc`, so values filled in `modifier` are the ones drawn.
pub fn flatten_form(modifier: &mut DocumentModifier, doc: &PdfDocument) -> Result<()> {
    if parse_acroform(doc)?.is_none() {
        return Ok(());
    }

    let pages = crate::page::collect_pages(doc)?;
    for page_info in &pages {
        let Some(PdfObject::Dict(mut page_dict)) = object_at(modifier, doc, &page_info.page_ref)
        else {
            continue;
        };
        let Some(PdfObject::Array(annots)) = page_dict
            .get(b"Annots")
            .and_then(|a| direct(modifier, doc, a))
        else {
            continue;
        };

        let mut remaining = Vec::new();
        let mut drawn = String::new();
        let mut removed_widget = false;
        let mut resources = effective_resources(modifier, doc, &page_dict, page_info);
        let mut forms = PlacedForms::beside(xobjects_of(modifier, doc, &resources));

        for item in &annots {
            let Some(PdfObject::Dict(annot)) = direct(modifier, doc, item) else {
                remaining.push(item.clone());
                continue;
            };
            if annot.get_name(b"Subtype") != Some(b"Widget") {
                remaining.push(item.clone());
                continue;
            }
            removed_widget = true;
            if let Some((form, matrix)) = shown_appearance(&annot, |r| object_at(modifier, doc, r))
            {
                drawn += &forms.draw(form, matrix);
            }
        }

        if !removed_widget {
            continue;
        }
        if remaining.is_empty() {
            page_dict.remove(b"Annots");
        } else {
            page_dict.insert(b"Annots".to_vec(), PdfObject::Array(remaining));
        }
        if !drawn.is_empty() {
            add_drawn_content(modifier, doc, &mut page_dict, &drawn);
            let xobjects = PdfObject::Dict(forms.into_xobjects());
            resources.insert(b"XObject".to_vec(), xobjects);
            page_dict.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
        }
        modifier.set_object(page_info.page_ref.obj_num, PdfObject::Dict(page_dict));
    }

    // Remove AcroForm from catalog
    let catalog_ref = modifier.catalog_ref();
    if let Some(PdfObject::Dict(mut catalog_dict)) = object_at(modifier, doc, &catalog_ref) {
        catalog_dict.remove(b"AcroForm");
        modifier.set_object(catalog_ref.obj_num, PdfObject::Dict(catalog_dict));
    }

    Ok(())
}

/// The object `r` names: `modifier`'s, else `doc`'s.
fn object_at(modifier: &DocumentModifier, doc: &PdfDocument, r: &IndirectRef) -> Option<PdfObject> {
    modifier
        .find_referenced(r)
        .cloned()
        .or_else(|| doc.resolve(r).ok())
}

/// `obj`, resolved through [`object_at`] when it is a reference.
fn direct(modifier: &DocumentModifier, doc: &PdfDocument, obj: &PdfObject) -> Option<PdfObject> {
    match obj {
        PdfObject::Reference(r) => object_at(modifier, doc, r),
        other => Some(other.clone()),
    }
}

/// The resources that apply to the page: its own `/Resources`, else the
/// inherited ones, as a dictionary (a copy when it is a shared indirect
/// object).
fn effective_resources(
    modifier: &DocumentModifier,
    doc: &PdfDocument,
    page: &PdfDict,
    page_info: &crate::page::PageInfo,
) -> PdfDict {
    page.get(b"Resources")
        .or(page_info.resources_ref.as_deref())
        .and_then(|r| direct(modifier, doc, r))
        .and_then(|r| r.as_dict().cloned())
        .unwrap_or_default()
}

/// The XObjects `resources` already names.
fn xobjects_of(modifier: &DocumentModifier, doc: &PdfDocument, resources: &PdfDict) -> PdfDict {
    resources
        .get(b"XObject")
        .and_then(|x| direct(modifier, doc, x))
        .and_then(|x| x.as_dict().cloned())
        .unwrap_or_default()
}

/// Wrap `page`'s existing content in `q … Q` and append `drawn` after it.
fn add_drawn_content(
    modifier: &mut DocumentModifier,
    doc: &PdfDocument,
    page: &mut PdfDict,
    drawn: &str,
) {
    let existing = match page.remove(b"Contents") {
        Some(contents) => match direct(modifier, doc, &contents) {
            Some(PdfObject::Array(entries)) => entries,
            _ => vec![contents],
        },
        None => Vec::new(),
    };
    let add_stream = |data: &[u8]| {
        let (dict, data) = make_stream(data, true);
        PdfObject::Reference(modifier.add_object(PdfObject::Stream { dict, data }))
    };
    let contents = isolated_streams(existing, drawn, add_stream);
    page.insert(b"Contents".to_vec(), PdfObject::Array(contents));
}

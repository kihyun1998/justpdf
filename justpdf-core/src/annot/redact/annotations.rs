use std::collections::HashSet;

use crate::error::Result;
use crate::object::{PdfDict, PdfObject};
use crate::page::Rect;
use crate::parser::PdfDocument;

use super::{Area, corners, resolve_entry};

pub(super) struct ListedAnnotation {
    entry: PdfObject,
    pub(super) dict: PdfDict,
    subtype: PdfObject,
}

impl ListedAnnotation {
    pub(super) fn read(doc: &PdfDocument, entry: &PdfObject) -> Result<Self> {
        let dict = match resolve_entry(doc, Some(entry))? {
            PdfObject::Dict(dict) => dict,
            _ => PdfDict::new(),
        };
        Ok(Self {
            entry: entry.clone(),
            subtype: resolve_entry(doc, dict.get(b"Subtype"))?,
            dict,
        })
    }

    pub(super) fn has_subtype(&self, subtype: &[u8]) -> bool {
        self.subtype.as_name() == Some(subtype)
    }
}

pub(super) struct SortedAnnotations {
    pub(super) kept: Vec<PdfObject>,
    pub(super) removed: Vec<PdfObject>,
}

impl SortedAnnotations {
    pub(super) fn of(
        doc: &PdfDocument,
        annotations: &[ListedAnnotation],
        areas: &[&Area],
    ) -> Result<Self> {
        let mut goes = Vec::with_capacity(annotations.len());
        let mut parents = HashSet::new();
        for annotation in annotations {
            let meets = meets_an_area(doc, &annotation.dict, areas)?;
            if meets && annotation.has_subtype(b"Popup") {
                parents.extend(annotation.dict.get_ref(b"Parent"));
            }
            goes.push(
                meets
                    || annotation.has_subtype(b"Redact")
                    || has_a_popup_in_an_area(doc, &annotation.dict, areas)?,
            );
        }
        let mut popups = HashSet::new();
        for (annotation, goes) in annotations.iter().zip(&mut goes) {
            let entry = annotation.entry.as_reference();
            *goes |= entry.is_some_and(|r| parents.contains(r));
            if *goes {
                parents.extend(entry);
                popups.extend(annotation.dict.get_ref(b"Popup"));
            }
        }
        let is_popup_of_removed = |annotation: &ListedAnnotation| {
            let (entry, parent) = (&annotation.entry, annotation.dict.get_ref(b"Parent"));
            annotation.has_subtype(b"Popup")
                && (entry.as_reference().is_some_and(|r| popups.contains(r))
                    || parent.is_some_and(|r| parents.contains(r)))
        };
        let mut sorted = Self {
            kept: Vec::new(),
            removed: Vec::new(),
        };
        for (annotation, goes) in annotations.iter().zip(goes) {
            let entries = if goes || is_popup_of_removed(annotation) {
                &mut sorted.removed
            } else {
                &mut sorted.kept
            };
            entries.push(annotation.entry.clone());
        }
        Ok(sorted)
    }
}

fn has_a_popup_in_an_area(
    doc: &PdfDocument,
    annotation: &PdfDict,
    areas: &[&Area],
) -> Result<bool> {
    let Some(popup) = annotation.get(b"Popup") else {
        return Ok(false);
    };
    let popup = ListedAnnotation::read(doc, popup)?;
    Ok(popup.has_subtype(b"Popup") && meets_an_area(doc, &popup.dict, areas)?)
}

fn meets_an_area(doc: &PdfDocument, annotation: &PdfDict, areas: &[&Area]) -> Result<bool> {
    let rect = resolve_entry(doc, annotation.get(b"Rect"))?;
    let numbers = rect.as_array().unwrap_or_default().iter().take(4);
    let numbers = numbers.map(|number| resolve_entry(doc, Some(number)));
    let rect = Rect::from_pdf_array(&numbers.collect::<Result<Vec<PdfObject>>>()?);
    let Some(rect) = rect else {
        return Ok(annotation.contains_key(b"Subtype"));
    };
    Ok(areas.iter().any(|area| area.meets(&corners(&rect))))
}

use std::collections::HashSet;

use crate::error::Result;
use crate::object::{PdfDict, PdfObject};
use crate::page::Rect;
use crate::parser::PdfDocument;

use super::{Area, corners, resolve_entry};

pub(super) struct ListedAnnotation {
    entry: PdfObject,
    pub(super) dict: PdfDict,
    is_popup: bool,
}

impl ListedAnnotation {
    pub(super) fn read(doc: &PdfDocument, entry: &PdfObject) -> Result<Self> {
        let dict = dict_at(doc, Some(entry))?;
        Ok(Self {
            entry: entry.clone(),
            is_popup: is_popup(doc, &dict)?,
            dict,
        })
    }

    pub(super) fn has_subtype(&self, subtype: &[u8]) -> bool {
        self.dict.get_name(b"Subtype") == Some(subtype)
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
            if meets && annotation.is_popup {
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
            annotation.is_popup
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

fn dict_at(doc: &PdfDocument, entry: Option<&PdfObject>) -> Result<PdfDict> {
    Ok(match resolve_entry(doc, entry)? {
        PdfObject::Dict(dict) => dict,
        _ => PdfDict::new(),
    })
}

fn is_popup(doc: &PdfDocument, annotation: &PdfDict) -> Result<bool> {
    let subtype = resolve_entry(doc, annotation.get(b"Subtype"))?;
    Ok(subtype.as_name() == Some(b"Popup"))
}

fn has_a_popup_in_an_area(
    doc: &PdfDocument,
    annotation: &PdfDict,
    areas: &[&Area],
) -> Result<bool> {
    let popup = dict_at(doc, annotation.get(b"Popup"))?;
    Ok(is_popup(doc, &popup)? && meets_an_area(doc, &popup, areas)?)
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

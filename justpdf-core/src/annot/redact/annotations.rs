use std::collections::HashSet;

use crate::error::Result;
use crate::object::{PdfDict, PdfObject};
use crate::page::Rect;
use crate::parser::PdfDocument;

use super::{Area, corners, resolve_entry};

pub(super) struct ListedAnnotation {
    entry: PdfObject,
    pub(super) dict: PdfDict,
}

impl ListedAnnotation {
    pub(super) fn read(doc: &PdfDocument, entry: &PdfObject) -> Result<Self> {
        let dict = match resolve_entry(doc, Some(entry))? {
            PdfObject::Dict(dict) => dict,
            _ => PdfDict::new(),
        };
        Ok(Self {
            entry: entry.clone(),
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
        let goes_itself = annotations
            .iter()
            .map(|annotation| {
                Ok(annotation.has_subtype(b"Redact")
                    || meets_an_area(doc, &annotation.dict, areas)?)
            })
            .collect::<Result<Vec<bool>>>()?;
        let mut parents = HashSet::new();
        let mut popups = HashSet::new();
        for (annotation, &goes_itself) in annotations.iter().zip(&goes_itself) {
            if goes_itself {
                parents.extend(annotation.entry.as_reference());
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
        for (annotation, goes_itself) in annotations.iter().zip(goes_itself) {
            let entries = if goes_itself || is_popup_of_removed(annotation) {
                &mut sorted.removed
            } else {
                &mut sorted.kept
            };
            entries.push(annotation.entry.clone());
        }
        Ok(sorted)
    }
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

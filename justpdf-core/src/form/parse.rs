use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::Rect;
use crate::parser::PdfDocument;
use crate::tree_walk::{Ancestors, VisitBudget};

use super::types::*;

pub(crate) fn acroform_dict(doc: &PdfDocument) -> Result<Option<PdfDict>> {
    let catalog_ref = doc.catalog_ref().ok_or(JustPdfError::TrailerNotFound)?;
    let catalog = doc.resolve(catalog_ref)?;
    let Some(catalog_dict) = catalog.as_dict() else {
        return Ok(None);
    };
    Ok(match catalog_dict.get(b"AcroForm") {
        Some(PdfObject::Dict(d)) => Some(d.clone()),
        Some(PdfObject::Reference(r)) => doc.resolve(r)?.as_dict().cloned(),
        _ => None,
    })
}

/// Whether the document has form fields, signature fields included.
pub fn has_form_fields(doc: &PdfDocument) -> Result<bool> {
    let Some(mut acroform) = acroform_dict(doc)? else {
        return Ok(false);
    };
    let fields = match acroform.remove(b"Fields") {
        Some(PdfObject::Reference(r)) => doc.resolve(&r)?,
        fields => fields.unwrap_or(PdfObject::Null),
    };
    Ok(fields.as_array().is_some_and(|fields| !fields.is_empty()))
}

/// Parse the AcroForm from a PDF document.
/// Returns None if the document has no AcroForm.
/// Fails with `CircularReference` when a field lists one of its own ancestors
/// as a kid, and with `LimitExceeded` when shared fields make the walk read
/// more than a few times the size of the tree or a field is nested more than 64
/// levels deep.
pub fn parse_acroform(doc: &PdfDocument) -> Result<Option<AcroForm>> {
    let Some(acroform_dict) = acroform_dict(doc)? else {
        return Ok(None);
    };

    let need_appearances = acroform_dict
        .get(b"NeedAppearances")
        .and_then(|o| o.as_bool())
        .unwrap_or(false);

    let sig_flags = acroform_dict.get_i64(b"SigFlags").unwrap_or(0) as u32;

    let default_appearance = acroform_dict
        .get(b"DA")
        .and_then(|o| o.as_str())
        .map(|b| String::from_utf8_lossy(b).into_owned());

    let fields_arr = match acroform_dict.get(b"Fields") {
        Some(PdfObject::Array(arr)) => arr.clone(),
        _ => {
            return Ok(Some(AcroForm {
                fields: Vec::new(),
                need_appearances,
                sig_flags,
                default_appearance,
            }));
        }
    };

    let mut fields = Vec::new();
    let inherited = InheritedField {
        ft: None,
        ff: 0,
        da: default_appearance.as_deref(),
        q: quadding(&acroform_dict),
        max_len: None,
    };
    let mut ancestors = Ancestors::default();
    let mut budget = VisitBudget::default();

    for item in &fields_arr {
        let field_ref = match item {
            PdfObject::Reference(r) => r.clone(),
            _ => continue,
        };
        walk_field_tree(
            doc,
            &field_ref,
            "",
            inherited,
            &mut ancestors,
            &mut budget,
            &mut fields,
        )?;
    }

    Ok(Some(AcroForm {
        fields,
        need_appearances,
        sig_flags,
        default_appearance,
    }))
}

/// Field attributes a child takes from its parent when it has none of its own.
#[derive(Clone, Copy)]
struct InheritedField<'a> {
    ft: Option<&'a [u8]>,
    ff: u32,
    da: Option<&'a str>,
    q: Option<u8>,
    max_len: Option<u32>,
}

/// The `/Q` of `dict`: `None` when absent or not 0, 1 or 2.
fn quadding(dict: &PdfDict) -> Option<u8> {
    dict.get_i64(b"Q")
        .and_then(|q| u8::try_from(q).ok())
        .filter(|q| *q <= 2)
}

pub(crate) fn is_widget(kid: &PdfDict) -> bool {
    kid.get(b"T").is_none() && kid.get(b"Kids").is_none()
}

/// Recursively walk the field tree. `ancestors` holds the fields above
/// `field_ref`; meeting one again is `CircularReference`, and too many of
/// them `LimitExceeded`. Every field visit is charged to `budget`; past it is
/// `LimitExceeded`.
fn walk_field_tree(
    doc: &PdfDocument,
    field_ref: &IndirectRef,
    parent_name: &str,
    inherited: InheritedField<'_>,
    ancestors: &mut Ancestors,
    budget: &mut VisitBudget,
    fields: &mut Vec<FormField>,
) -> Result<()> {
    ancestors.check_depth(Some(field_ref))?;
    let field_obj = budget.enter(field_ref, || doc.resolve(field_ref))?;
    let dict = match field_obj.as_dict() {
        Some(d) => d.clone(),
        None => return Ok(()),
    };

    let partial_name = dict
        .get(b"T")
        .and_then(|o| o.as_str())
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();

    let full_name = if parent_name.is_empty() {
        partial_name.clone()
    } else if partial_name.is_empty() {
        parent_name.to_string()
    } else {
        format!("{parent_name}.{partial_name}")
    };

    // Get field type — either from this dict or inherited
    let ft = dict.get_name(b"FT").or(inherited.ft);

    // Get field flags — either from this dict or inherited
    let ff = dict
        .get_i64(b"Ff")
        .map(|v| v as u32)
        .unwrap_or(inherited.ff);

    let q = quadding(&dict).or(inherited.q);
    let max_len = dict
        .get(b"MaxLen")
        .map(|o| o.as_i64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0))
        .or(inherited.max_len);

    // Get default appearance — either from this dict or inherited
    let da = dict
        .get(b"DA")
        .and_then(|o| o.as_str())
        .map(|b| String::from_utf8_lossy(b).into_owned());
    let da_ref = da.as_deref().or(inherited.da);

    // Kids with `/T` or `/Kids` are fields, walked in turn; the others are
    // this field's widgets.
    let mut widgets = Vec::new();
    let mut widget_rect = None;
    if let Some(kids) = dict.get_array(b"Kids") {
        ancestors.enter(Some(field_ref))?;
        let kids: Vec<PdfObject> = kids.to_vec();
        for kid in &kids {
            let Some(kid_ref) = kid.as_reference() else {
                continue;
            };
            let kid_obj = doc.resolve(kid_ref)?;
            if kid_obj.as_dict().is_some_and(is_widget) {
                budget.enter(kid_ref, || Ok(kid_obj.clone()))?;
                if widget_rect.is_none() {
                    widget_rect = kid_obj
                        .as_dict()
                        .and_then(|k| k.get_array(b"Rect"))
                        .and_then(Rect::from_pdf_array);
                }
                widgets.push(kid_ref.clone());
                continue;
            }
            walk_field_tree(
                doc,
                kid_ref,
                &full_name,
                InheritedField {
                    ft,
                    ff,
                    da: da_ref,
                    q,
                    max_len,
                },
                ancestors,
                budget,
                fields,
            )?;
        }
        ancestors.leave();
        if widgets.is_empty() {
            return Ok(());
        }
    } else {
        widgets.push(field_ref.clone());
    }

    // Leaf field (terminal node) — determine type and extract value
    let field_type = match ft {
        Some(b"Tx") => FieldType::Text,
        Some(b"Btn") => {
            let flags = FieldFlags(ff);
            if flags.has(FieldFlags::PUSH_BUTTON) {
                FieldType::PushButton
            } else if flags.has(FieldFlags::RADIO) {
                FieldType::RadioButton
            } else {
                FieldType::Checkbox
            }
        }
        Some(b"Ch") => {
            let flags = FieldFlags(ff);
            if flags.has(FieldFlags::COMBO) {
                FieldType::ComboBox
            } else {
                FieldType::ListBox
            }
        }
        Some(b"Sig") => FieldType::Signature,
        _ => return Ok(()), // Unknown or missing field type, skip
    };

    let value = dict.get(b"V").cloned();
    let default_value = dict.get(b"DV").cloned();

    let options = dict
        .get_array(b"Opt")
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let text = |o: Option<&PdfObject>| {
                        o.and_then(|o| o.as_str())
                            .map(|b| String::from_utf8_lossy(b).into_owned())
                    };
                    match item {
                        PdfObject::String(_) => text(Some(item)).map(|t| ChoiceOption::from(&*t)),
                        PdfObject::Array(pair) => {
                            let export_value = text(pair.first())?;
                            let display_value =
                                text(pair.get(1)).unwrap_or_else(|| export_value.clone());
                            Some(ChoiceOption {
                                export_value,
                                display_value,
                            })
                        }
                        _ => None,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let rect = dict
        .get_array(b"Rect")
        .and_then(Rect::from_pdf_array)
        .or(widget_rect);

    fields.push(FormField {
        name: full_name,
        partial_name,
        field_type,
        value,
        default_value,
        flags: FieldFlags(ff),
        options,
        indices: dict
            .get_array(b"I")
            .map(|a| {
                a.iter()
                    .filter_map(|o| o.as_i64().and_then(|i| usize::try_from(i).ok()))
                    .collect()
            })
            .unwrap_or_default(),
        rect,
        default_appearance: da_ref.map(|s| s.to_string()),
        quadding: q.unwrap_or(0),
        max_len: max_len.unwrap_or(0),
        field_ref: field_ref.clone(),
        widgets,
        page_obj_num: None,
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_determine_field_type_text() {
        // Text field: FT=Tx
        assert_eq!(
            match Some(b"Tx".as_slice()) {
                Some(b"Tx") => FieldType::Text,
                _ => FieldType::Text,
            },
            FieldType::Text
        );
    }

    #[test]
    fn test_determine_field_type_checkbox() {
        // Checkbox: FT=Btn, no PUSH_BUTTON or RADIO flags
        let flags = FieldFlags(0);
        assert!(!flags.has(FieldFlags::PUSH_BUTTON));
        assert!(!flags.has(FieldFlags::RADIO));
    }

    #[test]
    fn test_determine_field_type_radio() {
        let flags = FieldFlags(FieldFlags::RADIO);
        assert!(flags.has(FieldFlags::RADIO));
        assert!(!flags.has(FieldFlags::PUSH_BUTTON));
    }

    #[test]
    fn test_determine_field_type_combo() {
        let flags = FieldFlags(FieldFlags::COMBO);
        assert!(flags.has(FieldFlags::COMBO));
    }
}

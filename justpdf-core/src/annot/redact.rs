use std::fmt::Write;

use crate::content::{ContentOp, Operand, parse_content_stream, write_content};
use crate::error::{JustPdfError, Result};
use crate::object::{Number, PdfDict, PdfObject};
use crate::page::{Rect, collect_pages};
use crate::parser::PdfDocument;
use crate::writer::encode::make_stream;
use crate::writer::modify::DocumentModifier;

use super::types::AnnotColor;

/// Apply all redaction annotations on a given page.
///
/// This:
/// 1. Finds all Redact annotations on the page
/// 2. Removes text/image content that falls within redaction rects
/// 3. Draws overlay rectangles (black by default, or IC color)
/// 4. Removes the Redact annotations
/// 5. Removes the objects of the page's old `/Contents` from `modifier`,
///    except those still reachable from the catalog or the document info
///    dictionary, such as a stream another page shares. What is kept is
///    checked again when `modifier` is written or packed, and removed if it
///    is no longer reachable
///
/// Returns [`JustPdfError::AnnotationError`] when a Redact annotation on the
/// page has no `/Rect`, or one that is not an array of four numbers, and when
/// objects of `modifier` were packed into object streams, by
/// [`DocumentModifier::pack_object_streams`] or
/// [`pack_object_streams`](crate::writer::pack_object_streams).
///
/// Once this has found a Redact annotation and read the page content,
/// [`incremental_save`](crate::writer::incremental_save) refuses `modifier`
/// with [`JustPdfError::RedactionsApplied`]: the original revision it keeps
/// still holds what was erased. That includes a page with no content, where
/// nothing is erased. A full save ([`DocumentModifier::build`],
/// [`DocumentModifier::save`]) is unaffected. A page without Redact
/// annotations, and an `Err` from this, leave `modifier` as it was.
pub fn apply_redactions(
    modifier: &mut DocumentModifier,
    doc: &PdfDocument,
    page_index: usize,
) -> Result<()> {
    if modifier.has_packed_objects() {
        return Err(JustPdfError::AnnotationError {
            detail: "redactions must be applied before pack_object_streams".into(),
        });
    }

    let pages = collect_pages(doc)?;
    let page = pages
        .get(page_index)
        .ok_or_else(|| JustPdfError::AnnotationError {
            detail: format!("page index {page_index} out of range"),
        })?;

    let page_obj = doc.resolve(&page.page_ref)?;
    let page_dict = match page_obj.as_dict() {
        Some(d) => d.clone(),
        None => return Ok(()),
    };

    // Collect redaction rects and their properties
    let annots_arr = match page_dict.get(b"Annots") {
        Some(PdfObject::Array(arr)) => arr.clone(),
        Some(PdfObject::Reference(r)) => {
            let r = r.clone();
            match doc.resolve(&r)? {
                PdfObject::Array(arr) => arr,
                _ => return Ok(()),
            }
        }
        _ => return Ok(()),
    };

    let mut redact_rects: Vec<RedactInfo> = Vec::new();
    let mut remaining_annots: Vec<PdfObject> = Vec::new();

    for (index, item) in annots_arr.iter().enumerate() {
        let annot_dict = match item {
            PdfObject::Reference(r) => {
                let r = r.clone();
                match doc.resolve(&r)? {
                    PdfObject::Dict(d) => d,
                    _ => {
                        remaining_annots.push(item.clone());
                        continue;
                    }
                }
            }
            PdfObject::Dict(d) => d.clone(),
            _ => {
                remaining_annots.push(item.clone());
                continue;
            }
        };

        let subtype = annot_dict.get_name(b"Subtype").unwrap_or(b"");
        if subtype != b"Redact" {
            remaining_annots.push(item.clone());
            continue;
        }

        let rect = match resolve_entry(doc, annot_dict.get(b"Rect"))? {
            PdfObject::Null => Err("has no /Rect"),
            obj => obj
                .as_array()
                .and_then(Rect::from_pdf_array)
                .ok_or("has a /Rect that is not an array of four numbers"),
        }
        .map_err(|problem| JustPdfError::AnnotationError {
            detail: format!(
                "the Redact annotation at index {index} of /Annots on page {page_index} {problem}"
            ),
        })?;

        let color = annot_dict
            .get_array(b"IC")
            .and_then(AnnotColor::from_array)
            .unwrap_or(AnnotColor::Rgb(0.0, 0.0, 0.0));

        let overlay_text = annot_dict
            .get(b"OverlayText")
            .and_then(|o| o.as_str())
            .map(|b| String::from_utf8_lossy(b).into_owned());

        redact_rects.push(RedactInfo {
            rect,
            color,
            overlay_text,
        });
    }

    if redact_rects.is_empty() {
        return Ok(());
    }

    // Get and filter the content stream
    let content = get_page_content(doc, &page_dict)?;
    let ops = parse_content_stream(&content).map_err(|e| JustPdfError::AnnotationError {
        detail: format!("failed to parse content stream: {e}"),
    })?;
    modifier.mark_redactions_applied();

    let filtered_ops = filter_content_ops(&ops, &redact_rects);
    let mut new_content = write_content(&filtered_ops);

    // Add overlay rectangles
    let mut overlay = String::from("q\n");
    for info in &redact_rects {
        // Fill color
        match &info.color {
            AnnotColor::Gray(g) => {
                let _ = writeln!(overlay, "{} g", Number(*g));
            }
            AnnotColor::Rgb(r, g, b) => {
                let _ = writeln!(overlay, "{} {} {} rg", Number(*r), Number(*g), Number(*b));
            }
            AnnotColor::Cmyk(c, m, y, k) => {
                let _ = writeln!(
                    overlay,
                    "{} {} {} {} k",
                    Number(*c),
                    Number(*m),
                    Number(*y),
                    Number(*k)
                );
            }
        }
        let _ = writeln!(
            overlay,
            "{} {} {} {} re\nf",
            Number(info.rect.llx),
            Number(info.rect.lly),
            Number(info.rect.width()),
            Number(info.rect.height())
        );
    }
    overlay.push_str("Q\n");
    new_content.extend_from_slice(overlay.as_bytes());

    // Replace page content stream
    let (stream_dict, stream_data) = make_stream(&new_content, true);
    let content_ref = modifier.add_object(PdfObject::Stream {
        dict: stream_dict,
        data: stream_data,
    });

    let mut updated_page = page_dict.clone();
    updated_page.insert(b"Contents".to_vec(), PdfObject::Reference(content_ref));

    // Update annotations (remove redact annots)
    if remaining_annots.is_empty() {
        updated_page.remove(b"Annots");
    } else {
        updated_page.insert(b"Annots".to_vec(), PdfObject::Array(remaining_annots));
    }

    modifier.set_object(page.page_ref.obj_num, PdfObject::Dict(updated_page));
    if let Some(contents) = page_dict.get(b"Contents") {
        modifier.remove_replaced_content(contents);
    }

    Ok(())
}

struct RedactInfo {
    rect: Rect,
    color: AnnotColor,
    #[allow(dead_code)] // Used for future overlay text rendering
    overlay_text: Option<String>,
}

/// Filter content stream ops, removing text, `Do` and inline images that fall
/// within redaction rects.
fn filter_content_ops(ops: &[ContentOp], redact_rects: &[RedactInfo]) -> Vec<ContentOp> {
    let mut result = Vec::new();
    let mut in_text = false;
    // Track text position via Tm, Td, TD, T* operators
    let mut text_x: f64 = 0.0;
    let mut text_y: f64 = 0.0;
    let mut text_matrix_set = false;
    // Track CTM for image positioning
    let mut ctm_e: f64 = 0.0;
    let mut ctm_f: f64 = 0.0;
    let mut ctm_a: f64 = 1.0;
    let mut ctm_d: f64 = 1.0;
    let mut skip_text_block = false;

    for op in ops {
        let op_name = op.operator.as_slice();

        match op_name {
            b"BT" => {
                in_text = true;
                text_x = 0.0;
                text_y = 0.0;
                text_matrix_set = false;
                skip_text_block = false;
            }
            b"ET" => {
                if !skip_text_block {
                    result.push(op.clone());
                }
                in_text = false;
                skip_text_block = false;
                continue;
            }
            b"cm" => {
                // Track CTM for image positioning
                if op.operands.len() >= 6 {
                    ctm_a = operand_f64(&op.operands[0]);
                    ctm_d = operand_f64(&op.operands[3]);
                    ctm_e = operand_f64(&op.operands[4]);
                    ctm_f = operand_f64(&op.operands[5]);
                }
            }
            b"Tm" if in_text => {
                // Text matrix: a b c d e f
                if op.operands.len() >= 6 {
                    text_x = operand_f64(&op.operands[4]);
                    text_y = operand_f64(&op.operands[5]);
                    text_matrix_set = true;
                }
            }
            b"Td" | b"TD" if in_text => {
                if op.operands.len() >= 2 {
                    text_x += operand_f64(&op.operands[0]);
                    text_y += operand_f64(&op.operands[1]);
                    text_matrix_set = true;
                }
            }
            b"T*" if in_text => {
                // Move to next line (approximate: decrease y by leading)
                text_y -= 12.0; // approximate leading
                text_matrix_set = true;
            }
            _ => {}
        }

        if in_text {
            let is_text_showing = matches!(op_name, b"Tj" | b"TJ" | b"'" | b"\"");

            if is_text_showing && text_matrix_set {
                let in_redact = redact_rects
                    .iter()
                    .any(|info| point_in_rect(text_x, text_y, &info.rect));
                if in_redact {
                    // Skip this entire text block
                    skip_text_block = true;
                    // Remove previously added BT and text positioning ops
                    // by draining back to the last BT
                    while let Some(last) = result.last() {
                        if last.operator == b"BT" {
                            result.pop();
                            break;
                        }
                        result.pop();
                    }
                    continue;
                }
            }

            if skip_text_block {
                continue;
            }
        }

        // Check image Do operations and inline images
        if op_name == b"Do" || op_name == b"BI" {
            let img_rect = Rect {
                llx: ctm_e,
                lly: ctm_f,
                urx: ctm_e + ctm_a,
                ury: ctm_f + ctm_d,
            }
            .normalized();
            let in_redact = redact_rects
                .iter()
                .any(|info| rects_overlap(&img_rect, &info.rect));
            if in_redact {
                continue; // Skip this image
            }
        }

        result.push(op.clone());
    }

    result
}

fn operand_f64(op: &Operand) -> f64 {
    match op {
        Operand::Real(v) => *v,
        Operand::Integer(v) => *v as f64,
        _ => 0.0,
    }
}

/// Whether (`x`, `y`) is in the normalised `rect`, edges included.
fn point_in_rect(x: f64, y: f64, rect: &Rect) -> bool {
    x >= rect.llx && x <= rect.urx && y >= rect.lly && y <= rect.ury
}

/// Whether the normalised rectangles `a` and `b` overlap with some area.
fn rects_overlap(a: &Rect, b: &Rect) -> bool {
    a.llx < b.urx && a.urx > b.llx && a.lly < b.ury && a.ury > b.lly
}

fn resolve_entry(doc: &PdfDocument, entry: Option<&PdfObject>) -> Result<PdfObject> {
    match entry {
        Some(PdfObject::Reference(r)) => doc.resolve(r),
        Some(obj) => Ok(obj.clone()),
        None => Ok(PdfObject::Null),
    }
}

fn get_page_content(doc: &PdfDocument, page_dict: &PdfDict) -> Result<Vec<u8>> {
    let streams = match resolve_entry(doc, page_dict.get(b"Contents"))? {
        PdfObject::Array(items) => items,
        single => vec![single],
    };
    let mut content = Vec::new();
    for item in &streams {
        if let PdfObject::Stream { dict, data } = resolve_entry(doc, Some(item))? {
            content.extend_from_slice(&doc.decode_stream(&dict, &data)?);
            content.push(b'\n');
        }
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Operand;

    fn redact_at(corners: [i64; 4]) -> Vec<RedactInfo> {
        let rect = Rect::from_pdf_array(&corners.map(PdfObject::Integer)).unwrap();
        vec![RedactInfo {
            rect,
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }]
    }

    fn op(operator: &str, operands: Vec<Operand>) -> ContentOp {
        ContentOp {
            operator: operator.as_bytes().to_vec(),
            operands,
        }
    }

    #[test]
    fn a_redact_rect_written_upper_right_first_still_erases_text() {
        let ops = vec![
            op("BT", vec![]),
            op("Td", vec![Operand::Real(150.0), Operand::Real(710.0)]),
            op("Tj", vec![Operand::String(b"Secret".to_vec())]),
            op("ET", vec![]),
        ];
        let filtered = filter_content_ops(&ops, &redact_at([300, 720, 100, 700]));
        assert!(filtered.iter().all(|op| op.operator != b"Tj"));
    }

    #[test]
    fn a_flipped_image_inside_the_redact_rect_is_removed() {
        // `cm` with a negative d draws the image from y = 760 down to 710.
        let ops = vec![
            op("q", vec![]),
            op(
                "cm",
                [100.0, 0.0, 0.0, -50.0, 150.0, 760.0]
                    .map(Operand::Real)
                    .to_vec(),
            ),
            op("Do", vec![Operand::Name(b"Im1".to_vec())]),
            op("Q", vec![]),
        ];
        let filtered = filter_content_ops(&ops, &redact_at([100, 700, 300, 720]));
        assert!(filtered.iter().all(|op| op.operator != b"Do"));
    }

    #[test]
    fn test_point_in_rect() {
        let rect = Rect {
            llx: 100.0,
            lly: 200.0,
            urx: 300.0,
            ury: 220.0,
        };
        assert!(point_in_rect(150.0, 210.0, &rect));
        assert!(point_in_rect(100.0, 200.0, &rect)); // edge
        assert!(!point_in_rect(50.0, 210.0, &rect));
        assert!(!point_in_rect(150.0, 250.0, &rect));
    }

    #[test]
    fn test_rects_overlap() {
        let a = Rect {
            llx: 0.0,
            lly: 0.0,
            urx: 100.0,
            ury: 100.0,
        };
        let b = Rect {
            llx: 50.0,
            lly: 50.0,
            urx: 150.0,
            ury: 150.0,
        };
        assert!(rects_overlap(&a, &b));

        let c = Rect {
            llx: 200.0,
            lly: 200.0,
            urx: 300.0,
            ury: 300.0,
        };
        assert!(!rects_overlap(&a, &c));
    }

    #[test]
    fn test_filter_removes_text_in_redact_rect() {
        let ops = vec![
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Td".to_vec(),
                operands: vec![Operand::Real(150.0), Operand::Real(710.0)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"Secret".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        let redact = vec![RedactInfo {
            rect: Rect {
                llx: 100.0,
                lly: 700.0,
                urx: 300.0,
                ury: 720.0,
            },
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }];

        let filtered = filter_content_ops(&ops, &redact);
        // BT/Td/Tj/ET should all be removed
        assert!(
            filtered.iter().all(|op| op.operator != b"Tj"),
            "Tj should be removed"
        );
        assert!(
            filtered.iter().all(|op| op.operator != b"BT"),
            "BT should be removed"
        );
    }

    #[test]
    fn test_filter_keeps_text_outside_redact_rect() {
        let ops = vec![
            ContentOp {
                operator: b"BT".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"Td".to_vec(),
                operands: vec![Operand::Real(150.0), Operand::Real(500.0)],
            },
            ContentOp {
                operator: b"Tj".to_vec(),
                operands: vec![Operand::String(b"Public".to_vec())],
            },
            ContentOp {
                operator: b"ET".to_vec(),
                operands: vec![],
            },
        ];

        let redact = vec![RedactInfo {
            rect: Rect {
                llx: 100.0,
                lly: 700.0,
                urx: 300.0,
                ury: 720.0,
            },
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }];

        let filtered = filter_content_ops(&ops, &redact);
        assert_eq!(filtered.len(), 4); // All ops kept
    }

    #[test]
    fn test_filter_removes_inline_image_in_redact_rect() {
        let image = |x: f64| {
            vec![
                ContentOp {
                    operator: b"q".to_vec(),
                    operands: vec![],
                },
                ContentOp {
                    operator: b"cm".to_vec(),
                    operands: [200.0, 0.0, 0.0, 100.0, x, 705.0]
                        .map(Operand::Real)
                        .to_vec(),
                },
                ContentOp {
                    operator: b"BI".to_vec(),
                    operands: vec![Operand::InlineImage {
                        dict: vec![(b"W".to_vec(), Operand::Integer(1))],
                        data: vec![x as u8],
                    }],
                },
                ContentOp {
                    operator: b"Q".to_vec(),
                    operands: vec![],
                },
            ]
        };
        let ops = [image(150.0), image(1000.0)].concat();
        let redact = vec![RedactInfo {
            rect: Rect {
                llx: 100.0,
                lly: 700.0,
                urx: 400.0,
                ury: 820.0,
            },
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }];

        let filtered = filter_content_ops(&ops, &redact);
        let kept: Vec<_> = filtered.iter().filter(|op| op.operator == b"BI").collect();
        assert_eq!(kept, vec![&ops[6]]);
        assert_eq!(filtered.len(), ops.len() - 1);
    }

    #[test]
    fn test_filter_removes_image_in_redact_rect() {
        let ops = vec![
            ContentOp {
                operator: b"q".to_vec(),
                operands: vec![],
            },
            ContentOp {
                operator: b"cm".to_vec(),
                operands: vec![
                    Operand::Real(200.0),
                    Operand::Real(0.0),
                    Operand::Real(0.0),
                    Operand::Real(100.0),
                    Operand::Real(150.0),
                    Operand::Real(705.0),
                ],
            },
            ContentOp {
                operator: b"Do".to_vec(),
                operands: vec![Operand::Name(b"Im1".to_vec())],
            },
            ContentOp {
                operator: b"Q".to_vec(),
                operands: vec![],
            },
        ];

        let redact = vec![RedactInfo {
            rect: Rect {
                llx: 100.0,
                lly: 700.0,
                urx: 400.0,
                ury: 820.0,
            },
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }];

        let filtered = filter_content_ops(&ops, &redact);
        // Do should be removed
        assert!(
            filtered.iter().all(|op| op.operator != b"Do"),
            "Do should be removed"
        );
    }
}

//! Where an annotation's appearance is drawn (ISO 32000-2 §12.5.5): which
//! appearance stream applies and the matrix that maps it onto `/Rect`.

use crate::object::{IndirectRef, Number, PdfDict, PdfObject};
use crate::page::Rect;

/// A form XObject dictionary's `/Matrix` as `[a b c d e f]`, identity when
/// absent or short.
pub fn form_matrix(form: &PdfDict) -> [f64; 6] {
    match form.get_array(b"Matrix") {
        Some(m) if m.len() >= 6 => {
            let n = |i: usize, default: f64| m[i].as_f64().unwrap_or(default);
            [
                n(0, 1.0),
                n(1, 0.0),
                n(2, 0.0),
                n(3, 1.0),
                n(4, 0.0),
                n(5, 0.0),
            ]
        }
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    }
}

/// The matrix A of §12.5.5 as `[a b c d e f]`: it scales and translates the
/// appearance form's `/BBox`, transformed by its `/Matrix`, onto `rect`. The
/// form is then drawn with `Matrix × A` on top of the CTM. `None` without a
/// `/BBox`, or when that box has no width or height.
pub fn appearance_matrix(form: &PdfDict, rect: &Rect) -> Option<[f64; 6]> {
    let bbox = form.get_array(b"BBox").and_then(Rect::from_pdf_array)?;
    let bounds = bbox.transformed_bounds(form_matrix(form));
    let (w, h) = (bounds.urx - bounds.llx, bounds.ury - bounds.lly);
    if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
        return None;
    }
    let (sx, sy) = (rect.width() / w, rect.height() / h);
    Some([
        sx,
        0.0,
        0.0,
        sy,
        rect.llx - bounds.llx * sx,
        rect.lly - bounds.lly * sy,
    ])
}

/// The normal appearance of `annot`: `/AP /N` when it is a stream, else the
/// entry of that state dictionary its `/AS` names, as (its reference when
/// indirect, the stream). `None` when there is none. `resolve` resolves
/// references.
pub fn normal_appearance(
    annot: &PdfDict,
    resolve: impl Fn(&IndirectRef) -> Option<PdfObject>,
) -> Option<(Option<IndirectRef>, PdfObject)> {
    let direct = |o: &PdfObject| match o {
        PdfObject::Reference(r) => Some((Some(r.clone()), resolve(r)?)),
        other => Some((None, other.clone())),
    };
    let (_, ap) = direct(annot.get(b"AP")?)?;
    let (mut obj_ref, mut normal) = direct(ap.as_dict()?.get(b"N")?)?;
    if let PdfObject::Dict(states) = &normal {
        let state = states.get(annot.get_name(b"AS")?)?.clone();
        (obj_ref, normal) = direct(&state)?;
    }
    matches!(normal, PdfObject::Stream { .. }).then_some((obj_ref, normal))
}

pub(crate) fn shown_appearance(
    annot: &PdfDict,
    resolve: impl Fn(&IndirectRef) -> Option<PdfObject>,
) -> Option<(IndirectRef, [f64; 6])> {
    if is_hidden(annot) {
        return None;
    }
    let (form_ref, form) = normal_appearance(annot, resolve)?;
    let PdfObject::Stream { dict, .. } = form else {
        return None;
    };
    let rect = annot
        .get_array(b"Rect")
        .and_then(Rect::from_pdf_array)
        .filter(|rect| rect.width() > 0.0 && rect.height() > 0.0)?;
    Some((form_ref?, appearance_matrix(&dict, &rect)?))
}

#[derive(Default)]
pub(crate) struct PlacedForms {
    xobjects: PdfDict,
    names_tried: usize,
}

impl PlacedForms {
    pub(crate) fn beside(xobjects: PdfDict) -> Self {
        Self {
            xobjects,
            names_tried: 0,
        }
    }

    pub(crate) fn draw(&mut self, form: IndirectRef, matrix: [f64; 6]) -> String {
        let name = loop {
            let name = format!("Flat{}", self.names_tried);
            self.names_tried += 1;
            if !self.xobjects.contains_key(name.as_bytes()) {
                break name;
            }
        };
        let [a, b, c, d, e, f] = matrix.map(Number);
        let drawn = format!("q\n{a} {b} {c} {d} {e} {f} cm\n/{name} Do\nQ\n");
        self.xobjects
            .insert(name.into_bytes(), PdfObject::Reference(form));
        drawn
    }

    pub(crate) fn into_xobjects(self) -> PdfDict {
        self.xobjects
    }
}

pub(crate) fn isolated_streams(
    streams: impl IntoIterator<Item = PdfObject>,
    drawn_after: &str,
    mut add_stream: impl FnMut(&[u8]) -> PdfObject,
) -> Vec<PdfObject> {
    let mut isolated = vec![add_stream(b"q\n")];
    isolated.extend(streams);
    isolated.push(add_stream(format!("\nQ\n{drawn_after}").as_bytes()));
    isolated
}

/// Whether `annot`'s `/F` has Hidden (bit 2) or NoView (bit 6) set.
pub fn is_hidden(annot: &PdfDict) -> bool {
    let flags = annot.get_i64(b"F").unwrap_or(0);
    flags & 0x02 != 0 || flags & 0x20 != 0
}

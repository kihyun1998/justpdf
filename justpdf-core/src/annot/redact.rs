mod annotations;
mod image;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;

use crate::content::interpret::{
    ContentResources, ContentVisitor, DocResources, Glyph, GraphicsState, InterpretOptions, Matrix,
    PaintedPath, RepeatBudget, Show, TextState, interpret,
};
use crate::content::path::{Clip, Point};
use crate::content::{
    ContentOp, Operand, content_op, isolated, parse_content_stream, write_content,
};
use crate::error::{JustPdfError, Result};
use crate::image::resolved_without_data;
use crate::object::{IndirectRef, Number, PdfDict, PdfObject};
use crate::page::contents::read_page_content;
use crate::page::{Rect, listed_page};
use crate::parser::PdfDocument;
use crate::writer::encode::make_stream;
use crate::writer::modify::DocumentModifier;
use crate::writer::originals::{ErasedOriginals, PageChange, Painted};

use self::annotations::{ListedAnnotation, SortedAnnotations};
use self::image::{OverwrittenImage, overwritten_inline_image, unit_square};
use super::types::AnnotColor;

/// Apply all redaction annotations on a given page.
///
/// This:
/// 1. Finds all Redact annotations on the page. The areas of one are the
///    quadrilaterals of its `/QuadPoints`, or its `/Rect` where it has none.
///    Where `/QuadPoints` is malformed, the quadrilaterals that can be read
///    and the `/Rect` are both areas
/// 2. Removes each glyph whose box overlaps an area, keeping the
///    positions of the others, and `/ActualText`, `/Alt` and `/E` from the
///    marked content around a removed glyph
/// 3. Overwrites the pixels of each image that overlap an area with the colour
///    of step 5, in the image's colour space, and makes its mask opaque there.
///    The page then draws a new image, stored with `FlateDecode`; step 7 says
///    what becomes of the original. An image
///    that cannot be decoded is removed. Marked content around either loses the entries step 2 names
/// 4. Removes each painted path whose box, stroke included, overlaps an area,
///    and each shading (`sh`) whose clip does. A path that also clips keeps
///    the clip. A single filled rectangle that covers a whole area in one
///    colour stays. Removes a form that overlaps an area
/// 5. Paints the areas over the page (black by default, or IC color)
/// 6. Removes the Redact annotations, every other annotation of the page whose
///    `/Rect`, or that of its Popup, overlaps an area or cannot be read, the
///    Popup of each, and the page's `/Thumb`. Whether a Popup is open does not
///    matter. A removed form-field widget leaves its field, a field
///    left without a widget on a page goes with its value, and so does an
///    ancestor left without fields. A field that stays loses its value where
///    none of its widgets left takes the value from it. These annotations and
///    fields leave `modifier` also where something else names them, such as
///    the structure tree, which then refers to no object. What another page
///    lists in its `/Annots` stays there. The AcroForm's `/XFA`, which can hold
///    the same values and text a second time, goes from `modifier` with its
///    streams, also where no field does, and the catalog's `/NeedsRendering`
///    with it
/// 7. Removes the images, shadings, patterns, property lists, forms and soft
///    mask groups the page's old content or a removed annotation used and
///    nothing left on the page uses, where no other page of `modifier` uses
///    them either: the objects go with every entry that names them, in
///    whatever `/Resources`, and a reference to one from elsewhere, such as the
///    structure tree, reads as null. One that another page uses stays until
///    that page no longer does
/// 8. Removes the objects of the page's old `/Contents`, those of its
///    `/Resources` it replaced, and what the annotations and fields of step 6
///    led to, from `modifier`, except those still reachable from the catalog
///    or the document info dictionary, such as a stream another page shares;
///    the structure tree and the catalog's `/Perms` do not keep what step 6
///    removes. What is kept is checked again when `modifier` is written or
///    packed, and removed if it is no longer reachable
///
/// Returns [`JustPdfError::AnnotationError`] when a Redact annotation on the
/// page has no `/Rect`, or one that is not an array of four numbers, and when
/// objects of `modifier` were packed into object streams, by
/// [`DocumentModifier::pack_object_streams`] or
/// [`pack_object_streams`](crate::writer::pack_object_streams), or when
/// [`DocumentModifier::reorder_pages`] or [`DocumentModifier::select_pages`]
/// gave a page a second object, which would keep what is erased: apply
/// redactions before either. It is also returned for a form that exists only as
/// XFA, which step 6 would remove whole: `/NeedsRendering` is true and the
/// AcroForm has no field other than signatures. It is also returned, naming the
/// page, when the resources of a page, this one or another, lead to something
/// step 7 would remove and the page or a stream it runs cannot be read, so that
/// it cannot be told whether the page uses it. Returns
/// [`JustPdfError::ObjectNotFound`] when the page's `/Annots`, an annotation
/// in it, its `/Subtype` or `/Popup`, a `/Rect`, a `/QuadPoints`, the page
/// content, the AcroForm or what its `/XFA` names is an object the xref lists
/// but the file does not hold. An AcroForm, or an object its `/XFA` names, that
/// cannot be parsed is an error too, since what the XFA form holds could stay.
///
/// The page is the one at `page_index` in the list
/// [`collect_pages`](crate::page::collect_pages) gives for `doc`, also after
/// `modifier` moved or removed pages. An index past that list is
/// [`JustPdfError::PageOutOfRange`]. Where the pages cannot be listed, the error
/// of `collect_pages` is returned, also for a page that
/// [`get_page`](crate::page::get_page) finds and that can be rendered; so is
/// the error of walking the page tree `modifier` holds.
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
    if modifier.page_was_copied() {
        return Err(JustPdfError::AnnotationError {
            detail:
                "redactions must be applied before a page edit that gives a page a second object"
                    .into(),
        });
    }

    let page = listed_page(doc, page_index)?;

    let page_obj = doc.resolve(&page.page_ref)?;
    let page_dict = match page_obj.as_dict() {
        Some(d) => d.clone(),
        None => return Ok(()),
    };

    let annots_arr = match page_dict.get(b"Annots") {
        Some(PdfObject::Array(arr)) => arr.clone(),
        Some(PdfObject::Reference(r)) => {
            let r = r.clone();
            match doc.resolve_held(&r)? {
                PdfObject::Array(arr) => arr,
                _ => return Ok(()),
            }
        }
        _ => return Ok(()),
    };

    let annotations = annots_arr
        .iter()
        .map(|entry| ListedAnnotation::read(doc, entry))
        .collect::<Result<Vec<ListedAnnotation>>>()?;
    let mut redactions: Vec<RedactInfo> = Vec::new();

    for (index, annotation) in annotations.iter().enumerate() {
        if !annotation.has_subtype(b"Redact") {
            continue;
        }
        let annot_dict = &annotation.dict;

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

        redactions.push(RedactInfo {
            areas: redaction_areas(doc, annot_dict, &rect)?,
            color,
            overlay_text,
        });
    }

    if redactions.is_empty() {
        return Ok(());
    }

    let areas: Vec<&Area> = redactions.iter().flat_map(|info| &info.areas).collect();
    let annotations = SortedAnnotations::of(doc, &annotations, &areas)?;
    let removal = modifier.annotation_removal(
        doc,
        &annotations.removed,
        &annotations.kept,
        &page.page_ref,
    )?;
    let xfa = modifier.xfa_removal(doc)?;

    // Get and filter the content stream
    let content = get_page_content(doc, &page_dict)?;
    let ops = parse_content_stream(&content).map_err(|e| JustPdfError::AnnotationError {
        detail: format!("failed to parse content stream: {e}"),
    })?;
    let mut resources = DocResources::page(doc, page.resources_ref.as_deref());

    let held_page = modifier.find_referenced(&page.page_ref);
    let held_page = held_page.and_then(PdfObject::as_dict);
    let is_held = held_page.is_some();
    let mut updated_page = held_page.unwrap_or(&page_dict).clone();

    let pages = modifier.listed_pages()?;
    let resources_place = modifier.resources_place(&pages, &page.page_ref);
    let inherited = resources_place.as_ref();
    let inherited = inherited.and_then(|place| modifier.value_at(place));
    let held_resources = updated_page.get(b"Resources").or(inherited);
    let held_resources = held_resources.or(page.resources_ref.as_deref());
    let held_resources = held_resources.cloned();
    let mut new_resources = NewResources::replacing(modifier, held_resources.as_ref());
    let filtered = filter_content_ops(
        doc,
        &ops,
        &redactions,
        &page.media_box,
        &mut resources,
        &new_resources.category(modifier, b"XObject"),
    );
    let new_lists = new_resources.remove_replacement_text(modifier, &filtered.property_list_names);
    let new_entries = new_entries(new_lists, &filtered.images);
    let kept_annotations = removal.remaining(&annotations.kept);
    let originals = modifier.erased_originals(&PageChange {
        page: &page.page_ref,
        pages: &pages,
        resources: held_resources.as_ref(),
        resources_place,
        before: Painted {
            content: &ops,
            annotations: &annotations.removed,
        },
        after: is_held.then_some(Painted {
            content: &filtered.ops,
            annotations: &kept_annotations,
        }),
        new_entries: &new_entries,
    })?;
    modifier.mark_redactions_applied();

    let new_ops = filtered.ops.into_iter().enumerate();
    let new_ops = new_ops.filter(|(index, _)| !originals.selections.contains(index));
    let new_ops = new_ops.map(|(_, op)| op).collect();
    new_resources.remove_originals(modifier, &originals);
    new_resources.add_images(modifier, filtered.images);
    if new_resources.is_changed {
        new_resources.remove_entries(modifier, &originals.unused_copies);
    }
    let mut new_content = write_content(&isolated(new_ops, false));

    let mut overlay = String::from("q\n");
    for info in &redactions {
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
        for area in &info.areas {
            for (index, &(x, y)) in area.corners.iter().enumerate() {
                let operator = if index == 0 { "m" } else { "l" };
                let _ = writeln!(overlay, "{} {} {operator}", Number(x), Number(y));
            }
            overlay.push_str("f\n");
        }
    }
    overlay.push_str("Q\n");
    new_content.extend_from_slice(overlay.as_bytes());

    // Replace page content stream
    let (stream_dict, stream_data) = make_stream(&new_content, true);
    let content_ref = modifier.add_object(PdfObject::Stream {
        dict: stream_dict,
        data: stream_data,
    });

    updated_page.insert(b"Contents".to_vec(), PdfObject::Reference(content_ref));

    let mut replaced: Vec<PdfObject> = page_dict.get(b"Contents").cloned().into_iter().collect();
    let mut erased = Vec::new();
    if new_resources.is_changed {
        replaced.extend(held_resources);
        updated_page.insert(b"Resources".to_vec(), PdfObject::Dict(new_resources.dict));
        replaced.extend(new_resources.replaced);
    }

    replaced.extend(page_dict.get(b"Annots").cloned());
    updated_page.remove(b"Annots");
    erased.extend(page_dict.get(b"Thumb").cloned());
    erased.extend(updated_page.remove(b"Thumb"));
    if !kept_annotations.is_empty() {
        updated_page.insert(b"Annots".to_vec(), PdfObject::Array(kept_annotations));
    }

    if is_held {
        modifier.set_object(page.page_ref.obj_num, PdfObject::Dict(updated_page));
    }
    modifier.remove_annotations(removal);
    modifier.remove_xfa(xfa);
    modifier.remove_replaced_content(&replaced, &erased, originals.removal);

    Ok(())
}

struct RedactInfo {
    areas: Vec<Area>,
    color: AnnotColor,
    #[allow(dead_code)] // Used for future overlay text rendering
    overlay_text: Option<String>,
}

struct FilteredContent {
    ops: Vec<ContentOp>,
    property_list_names: BTreeSet<Vec<u8>>,
    images: Vec<(Vec<u8>, OverwrittenImage)>,
}

const MAX_REPEATED_IMAGE_COST: usize = 1 << 27;

struct RepeatedImages {
    costs: HashMap<IndirectRef, Option<usize>>,
    repeats: RepeatBudget,
}

impl RepeatedImages {
    fn overwrite(
        &mut self,
        doc: &PdfDocument,
        entry: &IndirectRef,
        placement: &Matrix,
        redactions: &[RedactInfo],
    ) -> Option<OverwrittenImage> {
        let known_cost = match self.costs.get(entry) {
            Some(cost) => (*cost)?,
            None => 0,
        };
        if !self.repeats.admits(entry, known_cost) {
            return None;
        }
        let image = OverwrittenImage::of_xobject(doc, entry, placement, redactions);
        let cost = image.as_ref().map(|image| image.cost);
        self.costs.insert(entry.clone(), cost);
        image
    }
}

fn form_names(
    doc: &PdfDocument,
    ops: &[ContentOp],
    resources: &dyn ContentResources,
) -> BTreeSet<Vec<u8>> {
    let mut names = names_used(ops, b"Do");
    names.retain(|name| {
        let xobject = resolved_without_data(resources.resource(b"XObject", name).as_ref(), doc);
        let PdfObject::Stream { dict, .. } = xobject else {
            return false;
        };
        resolved_without_data(dict.get(b"Subtype"), doc).as_name() == Some(b"Form")
    });
    names
}

fn names_used(ops: &[ContentOp], operator: &[u8]) -> BTreeSet<Vec<u8>> {
    ops.iter()
        .filter(|op| op.operator == operator)
        .filter_map(|op| op.operands.first()?.as_name())
        .map(<[u8]>::to_vec)
        .collect()
}

fn filter_content_ops(
    doc: &PdfDocument,
    ops: &[ContentOp],
    redactions: &[RedactInfo],
    page_box: &Rect,
    resources: &mut dyn ContentResources,
    held_xobjects: &PdfDict,
) -> FilteredContent {
    let areas: Vec<&Area> = redactions.iter().flat_map(|info| &info.areas).collect();
    let forms = form_names(doc, ops, resources);
    let erasure = Erasure::of(ops, &areas, &forms, page_box, resources);
    let drawn = names_used(ops, b"Do");
    let mut images = Vec::new();
    let mut repeated = RepeatedImages {
        costs: HashMap::new(),
        repeats: RepeatBudget::new(MAX_REPEATED_IMAGE_COST),
    };
    let mut result: Vec<ContentOp> = Vec::new();
    let mut property_list_names = BTreeSet::new();
    let mut emptied_bt: Option<usize> = None;
    let mut ctm_e: f64 = 0.0;
    let mut ctm_f: f64 = 0.0;
    let mut ctm_a: f64 = 1.0;
    let mut ctm_d: f64 = 1.0;

    for (index, op) in ops.iter().enumerate() {
        if erasure.dropped.contains(&index) {
            continue;
        }
        if erasure.unpainted.contains(&index) {
            result.push(content_op("n", Vec::new()));
            continue;
        }
        match op.operator.as_slice() {
            b"BT" => {
                let emptied = erasure.emptied_text_objects.contains(&index);
                emptied_bt = emptied.then_some(result.len());
            }
            b"ET" => {
                if emptied_bt.take().is_some_and(|bt| bt + 1 == result.len()) {
                    result.pop();
                    continue;
                }
            }
            b"Td" | b"Tm" | b"T*" if emptied_bt.is_some() => continue,
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                let erased = erasure.shows.get(&index);
                result.extend(rewrite_show(op, erased, emptied_bt.is_some()));
                continue;
            }
            b"BMC" | b"BDC" if erasure.sections.contains(&index) => {
                let section = without_section_replacement_text(op);
                if let Some(Operand::Name(name)) = section.operands.get(1) {
                    property_list_names.insert(name.clone());
                }
                result.push(section);
                continue;
            }
            b"cm" => {
                if op.operands.len() >= 6 {
                    ctm_a = operand_f64(&op.operands[0]);
                    ctm_d = operand_f64(&op.operands[3]);
                    ctm_e = operand_f64(&op.operands[4]);
                    ctm_f = operand_f64(&op.operands[5]);
                }
            }
            b"BI" if let Some(placement) = erasure.images.get(&index) => {
                let image = overwritten_inline_image(doc, op, placement, redactions, resources);
                result.extend(image);
                continue;
            }
            b"Do" if let Some(placement) = erasure.images.get(&index) => {
                let image = drawn_xobject(op, resources)
                    .and_then(|entry| repeated.overwrite(doc, &entry, placement, redactions));
                if let Some(image) = image {
                    let mut name = format!("Redacted{}", images.len() + 1).into_bytes();
                    while drawn.contains(&name) || held_xobjects.contains_key(&name) {
                        name.push(b'x');
                    }
                    result.push(content_op("Do", vec![Operand::Name(name.clone())]));
                    images.push((name, image));
                }
                continue;
            }
            b"Do" if draws_form(op, &forms) => {
                let form = Rect {
                    llx: ctm_e,
                    lly: ctm_f,
                    urx: ctm_e + ctm_a,
                    ury: ctm_f + ctm_d,
                }
                .normalized();
                if areas.iter().any(|area| area.overlaps(&corners(&form))) {
                    continue;
                }
            }
            _ => {}
        }

        result.push(op.clone());
    }

    FilteredContent {
        ops: result,
        property_list_names,
        images,
    }
}

fn draws_form(op: &ContentOp, forms: &BTreeSet<Vec<u8>>) -> bool {
    let name = op.operands.first().and_then(Operand::as_name);
    op.operator == b"Do" && name.is_some_and(|name| forms.contains(name))
}

fn drawn_xobject(op: &ContentOp, resources: &dyn ContentResources) -> Option<IndirectRef> {
    let entry = resources.resource(b"XObject", op.operands.first()?.as_name()?)?;
    entry.as_reference().cloned()
}

struct ErasedGlyph {
    tj_index: Option<usize>,
    bytes: Range<usize>,
    displacement: f64,
}

struct ErasedShow {
    glyphs: Vec<ErasedGlyph>,
    state: TextState,
}

struct Erasure {
    dropped: HashSet<usize>,
    unpainted: HashSet<usize>,
    shows: HashMap<usize, ErasedShow>,
    sections: HashSet<usize>,
    images: HashMap<usize, Matrix>,
    emptied_text_objects: HashSet<usize>,
}

impl Erasure {
    fn of(
        ops: &[ContentOp],
        areas: &[&Area],
        forms: &BTreeSet<Vec<u8>>,
        page_box: &Rect,
        resources: &mut dyn ContentResources,
    ) -> Self {
        let mut finder = ErasureFinder {
            areas,
            forms,
            page_box,
            dropped: HashSet::new(),
            unpainted: HashSet::new(),
            shows: HashMap::new(),
            sections: HashSet::new(),
            images: HashMap::new(),
            open_sections: Vec::new(),
            text_object: None,
            text_objects_with_erased_glyphs: HashSet::new(),
            text_objects_with_kept_glyphs: HashSet::new(),
            previous_erased: false,
        };
        interpret(
            ops,
            resources,
            Matrix::identity(),
            InterpretOptions::default(),
            &mut finder,
        );
        Self {
            dropped: finder.dropped,
            unpainted: finder.unpainted,
            shows: finder.shows,
            sections: finder.sections,
            images: finder.images,
            emptied_text_objects: &finder.text_objects_with_erased_glyphs
                - &finder.text_objects_with_kept_glyphs,
        }
    }
}

struct ErasureFinder<'a> {
    areas: &'a [&'a Area],
    forms: &'a BTreeSet<Vec<u8>>,
    page_box: &'a Rect,
    dropped: HashSet<usize>,
    unpainted: HashSet<usize>,
    shows: HashMap<usize, ErasedShow>,
    sections: HashSet<usize>,
    images: HashMap<usize, Matrix>,
    open_sections: Vec<usize>,
    text_object: Option<usize>,
    text_objects_with_erased_glyphs: HashSet<usize>,
    text_objects_with_kept_glyphs: HashSet<usize>,
    previous_erased: bool,
}

impl ErasureFinder<'_> {
    fn erase_in_open_sections(&mut self) {
        for &section in self.open_sections.iter().rev() {
            if !self.sections.insert(section) {
                break;
            }
        }
    }
}

impl ContentVisitor for ErasureFinder<'_> {
    fn op(&mut self, index: usize, op: &ContentOp, state: &GraphicsState) {
        match op.operator.as_slice() {
            b"BT" => self.text_object = Some(index),
            b"ET" => self.text_object = None,
            b"BMC" | b"BDC" => self.open_sections.push(index),
            b"EMC" => {
                self.open_sections.pop();
            }
            b"sh"
                if self
                    .areas
                    .iter()
                    .any(|area| area.shows_through(&state.clip, self.page_box)) =>
            {
                self.dropped.insert(index);
            }
            b"Do" | b"BI" if !draws_form(op, self.forms) => {
                let image = unit_square(&state.ctm);
                if self.areas.iter().any(|area| area.meets(&image)) {
                    self.images.insert(index, state.ctm);
                    self.erase_in_open_sections();
                }
            }
            _ => {}
        }
    }

    fn path(&mut self, op_index: usize, painted: &PaintedPath<'_>, state: &GraphicsState) {
        if !painted.is_filled && !painted.is_stroked {
            return;
        }
        let path_box = if painted.is_stroked {
            painted.path.stroke_box(&state.stroke)
        } else {
            painted.path.fill_box()
        };
        let is_one_colour = !painted.is_stroked && !state.has_pattern_fill && !state.has_soft_mask;
        let rectangle = painted.path.rectangle().filter(|_| is_one_colour);
        let is_erased = self.areas.iter().any(|area| {
            path_box.is_none_or(|path_box| area.meets(&corners(&path_box)))
                && !rectangle.is_some_and(|rectangle| {
                    area.is_inside(&rectangle)
                        && (state.clip.is_rectangle()
                            || !area.shows_through(&state.clip, self.page_box))
                })
        });
        if !is_erased {
            return;
        }
        if painted.is_clip {
            self.unpainted.insert(op_index);
        } else {
            self.dropped.extend(painted.path.construction());
            self.dropped.insert(op_index);
        }
    }

    fn glyph(&mut self, glyph: &Glyph<'_>, state: &GraphicsState) {
        let is_written_as_0 = glyph.width == 0.0
            && !glyph
                .font
                .is_some_and(|font| font.info.widths.leaves_out(glyph.cid));
        let erased = (is_written_as_0 && self.previous_erased)
            || self.areas.iter().any(|area| area.meets(&glyph.quad));
        self.previous_erased = erased;
        if !erased {
            self.text_objects_with_kept_glyphs.extend(self.text_object);
            return;
        }
        self.text_objects_with_erased_glyphs
            .extend(self.text_object);
        self.erase_in_open_sections();
        self.shows
            .entry(glyph.op_index)
            .or_insert_with(|| ErasedShow {
                glyphs: Vec::new(),
                state: state.text.clone(),
            })
            .glyphs
            .push(ErasedGlyph {
                tj_index: glyph.tj_index,
                bytes: glyph.byte_range.clone(),
                displacement: glyph.displacement,
            });
    }
}

fn is_whole_show(op: &ContentOp) -> bool {
    match (op.operator.as_slice(), op.operands.as_slice()) {
        (b"Tj" | b"'", [Operand::String(_)]) => true,
        (b"\"", [aw, ac, Operand::String(_)]) => aw.as_f64().is_some() && ac.as_f64().is_some(),
        (b"TJ", [Operand::Array(items)]) => items
            .iter()
            .all(|item| item.as_str().is_some() || item.as_f64().is_some()),
        _ => false,
    }
}

fn rewrite_show(op: &ContentOp, erased: Option<&ErasedShow>, emptied: bool) -> Vec<ContentOp> {
    if erased.is_none() && !emptied && is_whole_show(op) {
        return vec![op.clone()];
    }

    let shown = Show::of(op);
    let mut ops = Vec::new();
    for (operator, spacing) in [("Tw", shown.word_spacing), ("Tc", shown.char_spacing)] {
        ops.extend(spacing.map(|value| content_op(operator, vec![Operand::Real(value)])));
    }
    if emptied {
        return ops;
    }
    if shown.next_line {
        ops.push(content_op("T*", Vec::new()));
    }

    let mut show = ShowBuilder {
        ops,
        items: Vec::new(),
        pending: None,
    };
    let mut glyphs = erased
        .into_iter()
        .flat_map(|show| show.glyphs.iter().map(move |glyph| (glyph, &show.state)))
        .peekable();
    for (index, item) in shown.items.iter().enumerate() {
        let tj_index = shown.in_array.then_some(index);
        match item {
            Operand::String(string) => {
                let mut kept_from = 0;
                while let Some((glyph, state)) =
                    glyphs.next_if(|(glyph, _)| glyph.tj_index == tj_index)
                {
                    show.text(&string[kept_from..glyph.bytes.start]);
                    show.erase(glyph.displacement, state);
                    kept_from = glyph.bytes.end;
                }
                show.text(&string[kept_from..]);
            }
            Operand::Integer(_) | Operand::Real(_) if shown.in_array => show.adjust(item),
            _ => {}
        }
    }
    show.finish()
}

struct ShowBuilder<'a> {
    ops: Vec<ContentOp>,
    items: Vec<Operand>,
    pending: Option<(f64, &'a TextState)>,
}

impl<'a> ShowBuilder<'a> {
    fn text(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.settle();
            self.items.push(Operand::String(bytes.to_vec()));
        }
    }

    fn adjust(&mut self, number: &Operand) {
        match &mut self.pending {
            Some((total, state)) => *total += state.tj_displacement(operand_f64(number)),
            None => self.items.push(number.clone()),
        }
    }

    fn erase(&mut self, displacement: f64, state: &'a TextState) {
        let mut total = self.pending.take().map_or(0.0, |(total, _)| total) + displacement;
        while let Some(number) = self.items.pop_if(|item| item.as_f64().is_some()) {
            total += state.tj_displacement(operand_f64(&number));
        }
        self.pending = Some((total, state));
    }

    fn settle(&mut self) {
        let Some((displacement, state)) = self.pending.take() else {
            return;
        };
        if displacement == 0.0 {
            return;
        }
        if let Some(adjustment) = state.tj_adjustment(displacement) {
            self.items.push(Operand::Real(adjustment));
            return;
        }
        let sized = TextState {
            font_size: 1.0,
            ..state.clone()
        };
        if let Some(adjustment) = sized.tj_adjustment(displacement)
            && !state.font_name.is_empty()
        {
            self.flush();
            let set_size = |size| {
                let font = Operand::Name(state.font_name.clone());
                content_op(b"Tf", vec![font, Operand::Real(size)])
            };
            self.ops.extend([
                set_size(sized.font_size),
                content_op(b"TJ", vec![Operand::Array(vec![Operand::Real(adjustment)])]),
                set_size(state.font_size),
            ]);
        }
    }

    fn flush(&mut self) {
        if !self.items.is_empty() {
            let items = std::mem::take(&mut self.items);
            self.ops
                .push(content_op(b"TJ", vec![Operand::Array(items)]));
        }
    }

    fn finish(mut self) -> Vec<ContentOp> {
        self.settle();
        self.flush();
        self.ops
    }
}

const REPLACEMENT_TEXT: [&[u8]; 3] = [b"ActualText", b"Alt", b"E"];

fn without_section_replacement_text(op: &ContentOp) -> ContentOp {
    let mut section = op.clone();
    section.operands.truncate(2);
    for operand in &mut section.operands {
        if let Operand::Dict(entries) = operand {
            entries.retain(|(key, _)| !REPLACEMENT_TEXT.contains(&key.as_slice()));
        }
    }
    section
}

struct NewResources {
    dict: PdfDict,
    replaced: Vec<PdfObject>,
    is_changed: bool,
}

fn new_entries(
    property_lists: Vec<(Vec<u8>, PdfObject)>,
    images: &[(Vec<u8>, OverwrittenImage)],
) -> PdfObject {
    let images = images.iter();
    let images = images.map(|(name, image)| (name.clone(), image.without_samples()));
    dict_from([
        (b"Properties".to_vec(), dict_from(property_lists)),
        (b"XObject".to_vec(), dict_from(images)),
    ])
}

fn dict_from(entries: impl IntoIterator<Item = (Vec<u8>, PdfObject)>) -> PdfObject {
    let mut dict = PdfDict::new();
    for (key, value) in entries {
        dict.insert(key, value);
    }
    PdfObject::Dict(dict)
}

fn current_dict(modifier: &DocumentModifier, entry: &PdfObject) -> Option<PdfDict> {
    match entry {
        PdfObject::Reference(r) => modifier.find_object_pub(r.obj_num)?.as_dict().cloned(),
        direct => direct.as_dict().cloned(),
    }
}

impl NewResources {
    fn replacing(modifier: &DocumentModifier, resources: Option<&PdfObject>) -> Self {
        Self {
            dict: resources
                .and_then(|entry| current_dict(modifier, entry))
                .unwrap_or_default(),
            replaced: Vec::new(),
            is_changed: false,
        }
    }

    fn category(&self, modifier: &DocumentModifier, category: &[u8]) -> PdfDict {
        self.dict
            .get(category)
            .and_then(|entry| current_dict(modifier, entry))
            .unwrap_or_default()
    }

    fn replace_category(&mut self, category: &[u8], entries: PdfDict) {
        self.is_changed = true;
        self.replaced.extend(self.dict.remove(category));
        self.dict
            .insert(category.to_vec(), PdfObject::Dict(entries));
    }

    fn add_images(
        &mut self,
        modifier: &mut DocumentModifier,
        images: Vec<(Vec<u8>, OverwrittenImage)>,
    ) {
        if images.is_empty() {
            return;
        }
        let mut xobjects = self.category(modifier, b"XObject");
        for (name, image) in images {
            xobjects.insert(name, PdfObject::Reference(image.add_to(modifier)));
        }
        self.replace_category(b"XObject", xobjects);
    }

    fn remove_originals(&mut self, modifier: &DocumentModifier, originals: &ErasedOriginals) {
        self.remove_entries(modifier, &originals.entries);
        if originals.soft_masks.is_empty() {
            return;
        }
        let mut states = self.category(modifier, b"ExtGState");
        for name in &originals.soft_masks {
            let state = states.get(name);
            if let Some(mut state) = state.and_then(|entry| current_dict(modifier, entry)) {
                state.remove(b"SMask");
                self.replaced.extend(states.remove(name));
                states.insert(name.clone(), PdfObject::Dict(state));
            }
        }
        self.replace_category(b"ExtGState", states);
    }

    fn remove_entries(&mut self, modifier: &DocumentModifier, entries: &[(&[u8], Vec<u8>)]) {
        for of_category in entries.chunk_by(|(a, _), (b, _)| a == b) {
            let category = of_category[0].0;
            let mut left = self.category(modifier, category);
            for (_, name) in of_category {
                left.remove(name);
            }
            self.replace_category(category, left);
        }
    }

    fn remove_replacement_text(
        &mut self,
        modifier: &DocumentModifier,
        names: &BTreeSet<Vec<u8>>,
    ) -> Vec<(Vec<u8>, PdfObject)> {
        let mut properties = self.category(modifier, b"Properties");
        let named: Vec<&PdfObject> = names.iter().filter_map(|n| properties.get(n)).collect();
        let affected: Vec<(Vec<u8>, PdfObject)> = properties
            .iter()
            .filter(|(name, entry)| {
                names.contains(*name) || (entry.is_reference() && named.contains(entry))
            })
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect();
        let mut new_lists = Vec::new();
        for (name, entry) in affected {
            let Some(mut list) = current_dict(modifier, &entry) else {
                continue;
            };
            let removed: Vec<PdfObject> = REPLACEMENT_TEXT
                .iter()
                .filter_map(|key| list.remove(key))
                .collect();
            if !removed.is_empty() {
                self.replaced.push(entry);
                self.replaced.extend(removed);
                properties.insert(name.clone(), PdfObject::Dict(list.clone()));
                new_lists.push((name, PdfObject::Dict(list)));
            }
        }
        if !new_lists.is_empty() {
            self.replace_category(b"Properties", properties);
        }
        new_lists
    }
}

fn operand_f64(op: &Operand) -> f64 {
    match op {
        Operand::Real(v) => *v,
        Operand::Integer(v) => *v as f64,
        _ => 0.0,
    }
}

struct Area {
    corners: Vec<Point>,
}

impl Area {
    fn of_rect(rect: &Rect) -> Self {
        Self {
            corners: corners(rect).to_vec(),
        }
    }

    fn of_quadrilateral(points: [Point; 4]) -> Self {
        Self {
            corners: convex_hull(points.to_vec()),
        }
    }

    fn has_no_extent(&self) -> bool {
        let origin = self.corners[0];
        let across = self.corners.iter().map(|&corner| edge(origin, corner));
        let longest = across.map(|(x, y)| x.hypot(y)).fold(0.0, f64::max);
        let sides = self.corners.windows(2);
        let area: f64 = sides.map(|side| turn(origin, side[0], side[1])).sum();
        area <= 1e-9 * longest * longest
    }

    fn meets(&self, shape: &[Point; 4]) -> bool {
        !self.is_apart_from(shape, is_flat(shape))
    }

    fn overlaps(&self, shape: &[Point; 4]) -> bool {
        !self.is_apart_from(shape, false)
    }

    fn is_apart_from(&self, shape: &[Point; 4], contact_counts: bool) -> bool {
        let [origin, right, _, left] = *shape;
        let next = self.corners.iter().cycle().skip(1);
        let sides = self.corners.iter().zip(next).map(|(&a, &b)| edge(a, b));
        let mut directions = [
            (1.0, 0.0),
            (0.0, 1.0),
            edge(origin, right),
            edge(origin, left),
        ]
        .into_iter()
        .chain(sides)
        .filter(|&direction| direction != (0.0, 0.0));
        directions.any(|(x, y)| {
            let normal = (-y, x);
            let (Some(a), Some(b)) = (span(shape, normal), span(&self.corners, normal)) else {
                return false;
            };
            a.1 < b.0 || b.1 < a.0 || ((a.1 == b.0 || b.1 == a.0) && !contact_counts)
        })
    }

    fn is_inside(&self, quad: &[Point; 4]) -> bool {
        let is_beside_every_edge = |side: f64| {
            self.corners.iter().all(|&corner| {
                (0..4).all(|i| side * turn(quad[i], quad[(i + 1) % 4], corner) >= 0.0)
            })
        };
        !is_flat(quad) && (is_beside_every_edge(1.0) || is_beside_every_edge(-1.0))
    }

    fn shows_through(&self, clip: &Clip, page_box: &Rect) -> bool {
        clip.region(page_box)
            .is_some_and(|region| self.meets(&corners(&region)))
    }
}

fn redaction_areas(doc: &PdfDocument, annot: &PdfDict, rect: &Rect) -> Result<Vec<Area>> {
    let entry = resolve_entry(doc, annot.get(b"QuadPoints"))?;
    let numbers = match &entry {
        PdfObject::Null => return Ok(vec![Area::of_rect(rect)]),
        PdfObject::Array(items) => items
            .iter()
            .map(|item| Ok(resolve_entry(doc, Some(item))?.as_f64()))
            .collect::<Result<Vec<Option<f64>>>>()?,
        _ => Vec::new(),
    };
    let (quadrilaterals, rest) = numbers.as_chunks::<8>();
    let mut areas = Vec::new();
    let mut is_malformed = quadrilaterals.is_empty() || !rest.is_empty();
    for numbers in quadrilaterals {
        let [x1, y1, x2, y2, x3, y3, x4, y4] = numbers.map(|number| number.unwrap_or(f64::NAN));
        let points = [(x1, y1), (x2, y2), (x3, y3), (x4, y4)];
        if !points.iter().all(|(x, y)| x.is_finite() && y.is_finite()) {
            is_malformed = true;
            continue;
        }
        let area = Area::of_quadrilateral(points);
        is_malformed |= area.has_no_extent();
        areas.push(area);
    }
    if is_malformed {
        areas.push(Area::of_rect(rect));
    }
    Ok(areas)
}

fn convex_hull(mut points: Vec<Point>) -> Vec<Point> {
    points.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let chain = |points: &mut dyn Iterator<Item = &Point>| {
        let mut chain: Vec<Point> = Vec::new();
        for &point in points {
            while let [.., a, b] = chain[..]
                && turn(a, b, point) <= 0.0
            {
                chain.pop();
            }
            chain.push(point);
        }
        chain.pop();
        chain
    };
    let mut hull = chain(&mut points.iter());
    hull.extend(chain(&mut points.iter().rev()));
    hull
}

fn turn(from: Point, to: Point, then: Point) -> f64 {
    let (along, onward) = (edge(from, to), edge(from, then));
    along.0 * onward.1 - along.1 * onward.0
}

fn corners(rect: &Rect) -> [Point; 4] {
    [
        (rect.llx, rect.lly),
        (rect.urx, rect.lly),
        (rect.urx, rect.ury),
        (rect.llx, rect.ury),
    ]
}

fn is_flat(quad: &[Point; 4]) -> bool {
    let [origin, right, _, left] = *quad;
    let (across, up) = (edge(origin, right), edge(origin, left));
    let area = turn(origin, right, left).abs();
    area <= 1e-9 * across.0.hypot(across.1) * up.0.hypot(up.1)
}

fn edge(from: Point, to: Point) -> Point {
    (to.0 - from.0, to.1 - from.1)
}

fn span(points: &[Point], axis: Point) -> Option<(f64, f64)> {
    let mut span = (f64::INFINITY, f64::NEG_INFINITY);
    for (x, y) in points {
        let along = x * axis.0 + y * axis.1;
        if !along.is_finite() {
            return None;
        }
        span = (span.0.min(along), span.1.max(along));
    }
    Some(span)
}

pub(crate) fn resolve_entry(doc: &PdfDocument, entry: Option<&PdfObject>) -> Result<PdfObject> {
    match entry {
        Some(PdfObject::Reference(r)) => doc.resolve_held(r),
        Some(obj) => Ok(obj.clone()),
        None => Ok(PdfObject::Null),
    }
}

fn get_page_content(doc: &PdfDocument, page_dict: &PdfDict) -> Result<Vec<u8>> {
    let content = read_page_content(
        page_dict.get(b"Contents"),
        |r| doc.resolve_held(r).map(Cow::Owned),
        |dict, data| doc.decode_stream(dict, data),
    )?;
    Ok(content.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::content_op as op;
    use crate::content::interpret::MapResources;
    use crate::writer::DocumentBuilder;

    fn redact_at(corners: [i64; 4]) -> Vec<RedactInfo> {
        let rect = Rect::from_pdf_array(&corners.map(PdfObject::Integer)).unwrap();
        vec![RedactInfo {
            areas: vec![Area::of_rect(&rect)],
            color: AnnotColor::Rgb(0.0, 0.0, 0.0),
            overlay_text: None,
        }]
    }

    fn filtered(ops: &[ContentOp], redactions: &[RedactInfo]) -> Vec<ContentOp> {
        let page_box = Rect {
            llx: 0.0,
            lly: 0.0,
            urx: 612.0,
            ury: 792.0,
        };
        let doc = PdfDocument::from_bytes(DocumentBuilder::new().build().unwrap()).unwrap();
        filter_content_ops(
            &doc,
            ops,
            redactions,
            &page_box,
            &mut MapResources::default(),
            &PdfDict::new(),
        )
        .ops
    }

    #[test]
    fn a_redact_rect_written_upper_right_first_still_erases_text() {
        let ops = vec![
            op("BT", vec![]),
            op("Td", vec![Operand::Real(150.0), Operand::Real(710.0)]),
            op("Tj", vec![Operand::String(b"Secret".to_vec())]),
            op("ET", vec![]),
        ];
        let filtered = filtered(&ops, &redact_at([300, 720, 100, 700]));
        assert!(filtered.iter().all(|op| op.operator != b"Tj"));
    }

    #[test]
    fn text_after_the_end_of_an_emptied_text_object_stays() {
        let ops = vec![
            op("BT", vec![]),
            op("Td", vec![Operand::Real(150.0), Operand::Real(710.0)]),
            op("Tj", vec![Operand::String(b"Secret".to_vec())]),
            op("ET", vec![]),
            op("Td", vec![Operand::Integer(0), Operand::Integer(-300)]),
            op("Tj", vec![Operand::String(b"kept".to_vec())]),
        ];
        let filtered = filtered(&ops, &redact_at([100, 700, 300, 720]));
        assert_eq!(filtered, ops[4..]);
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
        let filtered = filtered(&ops, &redact_at([100, 700, 300, 720]));
        assert!(filtered.iter().all(|op| op.operator != b"Do"));
    }

    #[test]
    fn an_area_overlaps_a_rect_that_crosses_it_and_not_one_beside_it() {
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
        assert!(Area::of_rect(&a).overlaps(&corners(&b)));

        let c = Rect {
            llx: 200.0,
            lly: 200.0,
            urx: 300.0,
            ury: 300.0,
        };
        assert!(!Area::of_rect(&a).overlaps(&corners(&c)));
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

        let redact = redact_at([100, 700, 300, 720]);

        let filtered = filtered(&ops, &redact);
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

        let redact = redact_at([100, 700, 300, 720]);

        let filtered = filtered(&ops, &redact);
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
        let redact = redact_at([100, 700, 400, 820]);

        let filtered = filtered(&ops, &redact);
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

        let redact = redact_at([100, 700, 400, 820]);

        let filtered = filtered(&ops, &redact);
        // Do should be removed
        assert!(
            filtered.iter().all(|op| op.operator != b"Do"),
            "Do should be removed"
        );
    }
}

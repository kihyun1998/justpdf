//! Content-stream interpreter shared by text extraction and redaction.
//!
//! Walks parsed content operations, tracks the graphics and text state
//! (ISO 32000-2 §8.4, §9.3), and reports each operation with the state in
//! effect and each shown glyph with its position and box.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::content::path::{Clip, Path, PathEnd, StrokeStyle, is_construction};
use crate::content::{ContentOp, Operand, parse_content_stream};
use crate::font::{
    Encoding, EncodingCMap, FontInfo, ToUnicodeCMap, VerticalMetrics, cjk::CJKOrdering,
    descendant_font, parse_font_info, resolve_font_entries, type0_encoding_cmap, type3,
};
use crate::image::resolved_without_data;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::ocg::{self, OCConfig};
use crate::page::Rect;
use crate::parser::PdfDocument;

// ---------------------------------------------------------------------------
// 2D affine transformation matrix [a b 0; c d 0; e f 1]
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Matrix {
    pub fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// Multiply: self × other (row-vector convention as in PDF spec).
    pub fn concat(&self, other: &Matrix) -> Matrix {
        Matrix {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.e * other.a + self.f * other.c + other.e,
            f: self.e * other.b + self.f * other.d + other.f,
        }
    }

    /// Transform a point (x, y) by this matrix.
    pub fn transform_point(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    /// Translation matrix.
    pub fn translate(tx: f64, ty: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: tx,
            f: ty,
        }
    }

    /// Get the effective font size (y-scale factor).
    pub fn font_size_scale(&self) -> f64 {
        (self.b * self.b + self.d * self.d).sqrt()
    }

    fn from_operands(operands: &[Operand]) -> Option<Matrix> {
        if operands.len() < 6 {
            return None;
        }
        Some(Matrix {
            a: operands[0].as_f64()?,
            b: operands[1].as_f64()?,
            c: operands[2].as_f64()?,
            d: operands[3].as_f64()?,
            e: operands[4].as_f64()?,
            f: operands[5].as_f64()?,
        })
    }
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

/// A font dictionary interpreted for positioning and decoding glyphs.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedFont {
    pub(crate) info: FontInfo,
    pub(crate) cmap: Option<ToUnicodeCMap>,
    /// A Type0 font's encoding CMap, codes to CIDs.
    pub(crate) encoding: Option<EncodingCMap>,
    pub(crate) ordering: Option<CJKOrdering>,
    pub(crate) vertical: Option<VerticalMetrics>,
    pub(crate) bbox: Rect,
}

impl ResolvedFont {
    /// Width of a character code in glyph space (1/1000 text space units).
    pub(crate) fn char_width(&self, code: u32) -> f64 {
        self.info.widths.get_width(code)
    }

    /// Whether codes are read two bytes at a time.
    fn is_two_byte(&self) -> bool {
        matches!(self.info.encoding, Encoding::Identity) || self.info.subtype == b"Type0"
    }
}

pub(crate) const DEFAULT_GLYPH_BBOX: Rect = Rect {
    llx: 0.0,
    lly: -250.0,
    urx: 0.0,
    ury: 1000.0,
};

fn descriptor_height(font_b_box: Option<[f64; 4]>) -> Rect {
    match font_b_box {
        Some([_, y0, _, y1]) if y0 != y1 => Rect {
            llx: 0.0,
            lly: y0.min(y1),
            urx: 0.0,
            ury: y0.max(y1),
        },
        _ => DEFAULT_GLYPH_BBOX,
    }
}

/// Interpret a font dictionary: widths (`/W` for a Type0's descendant),
/// encoding, descriptor and ToUnicode.
pub(crate) fn load_font(doc: &PdfDocument, font_dict: &PdfDict) -> ResolvedFont {
    let font_dict = resolve_font_entries(font_dict, |r| doc.resolve(r).ok());
    let mut info = parse_font_info(&font_dict);

    let cmap = resolve_to_unicode(doc, &font_dict);
    if cmap.is_some() {
        info.to_unicode = None;
    }

    let mut encoding = None;
    let mut ordering = None;
    let mut vertical = None;
    if font_dict.get_name(b"Subtype") == Some(b"Type0") {
        let descendant = resolve_type0_descendant(doc, &font_dict, &mut info);
        let cmap = type0_encoding_cmap(
            &font_dict,
            |r| doc.resolve(r).ok(),
            |dict, data| doc.decode_stream(dict, data).ok(),
        );
        if cmap.wmode() == 1 {
            vertical = Some(VerticalMetrics::parse(&descendant));
        }
        encoding = Some(cmap);
        ordering = descendant
            .get_dict(b"CIDSystemInfo")
            .and_then(CJKOrdering::from_system_info);
    }

    let descriptor_bbox = info.descriptor.as_ref().and_then(|d| d.font_b_box);
    let bbox = if info.subtype == b"Type3" {
        type3::text_space_bbox(&font_dict, descriptor_bbox).unwrap_or(DEFAULT_GLYPH_BBOX)
    } else if has_borrowed_widths(&font_dict, &info) {
        Rect {
            urx: 1000.0,
            ..descriptor_height(descriptor_bbox)
        }
    } else {
        descriptor_height(descriptor_bbox)
    };

    ResolvedFont {
        info,
        cmap,
        encoding,
        ordering,
        vertical,
        bbox,
    }
}

/// Whether a font's widths are not known to be its own: it has no `/Widths` and
/// is not a Standard 14 font, so they are its substitute's or a default. Never for a Type0 font, whose widths are its
/// descendant's.
fn has_borrowed_widths(font_dict: &PdfDict, info: &FontInfo) -> bool {
    info.subtype != b"Type0" && font_dict.get_array(b"Widths").is_none() && !info.is_standard14
}

fn resolve_to_unicode(doc: &PdfDocument, font_dict: &PdfDict) -> Option<ToUnicodeCMap> {
    let tu_obj = font_dict.get(b"ToUnicode")?;
    match tu_obj {
        PdfObject::Reference(r) => {
            let obj = doc.resolve(r).ok()?;
            match obj {
                PdfObject::Stream { dict, data } => {
                    let decoded = doc.decode_stream(&dict, &data).ok()?;
                    Some(ToUnicodeCMap::parse(&decoded))
                }
                _ => None,
            }
        }
        PdfObject::Stream { dict, data } => {
            let decoded = doc.decode_stream(dict, data).ok()?;
            Some(ToUnicodeCMap::parse(&decoded))
        }
        _ => None,
    }
}

fn resolve_type0_descendant(
    doc: &PdfDocument,
    font_dict: &PdfDict,
    info: &mut FontInfo,
) -> PdfDict {
    let Some(descendant) = descendant_font(font_dict, |r| doc.resolve(r).ok()) else {
        return PdfDict::new();
    };
    let descendant = resolve_font_entries(&descendant, |r| doc.resolve(r).ok());
    let descendant_info = parse_font_info(&descendant);
    info.widths = descendant_info.widths;
    if info.descriptor.is_none() {
        info.descriptor = descendant_info.descriptor;
    }
    info.encoding = Encoding::Identity;
    descendant
}

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

/// A Form XObject ready to be interpreted.
pub(crate) struct FormXObject<'r> {
    /// The form stream's object, for cycle detection.
    pub(crate) id: IndirectRef,
    pub(crate) ops: Rc<[ContentOp]>,
    pub(crate) repeat_cost: usize,
    /// `/Matrix`, form space to user space.
    pub(crate) matrix: Matrix,
    /// The resources names inside the form resolve against.
    pub(crate) resources: Box<dyn ContentResources + 'r>,
    /// The form's `/OC` is hidden under the default configuration.
    pub(crate) hidden: bool,
}

pub(crate) struct ExtGState {
    pub(crate) font: Option<(Rc<ResolvedFont>, f64)>,
    pub(crate) line_width: Option<f64>,
    pub(crate) line_cap: Option<i64>,
    pub(crate) line_join: Option<i64>,
    pub(crate) miter_limit: Option<f64>,
    pub(crate) has_soft_mask: Option<bool>,
}

/// Where the interpreter looks up resource names.
pub(crate) trait ContentResources {
    /// The font named `name` in the `/Font` category.
    fn font(&mut self, name: &[u8]) -> Option<Rc<ResolvedFont>>;

    fn ext_gstate(&mut self, name: &[u8]) -> Option<ExtGState>;

    /// The Form XObject named `name` in the `/XObject` category. `None` for
    /// an image, a missing name or a stream that does not decode.
    fn form(&mut self, name: &[u8]) -> Option<FormXObject<'_>>;

    /// Whether optional content tagged with the `/Properties` entry `name`
    /// is hidden under the default configuration; `false` when there is no
    /// configuration or `name` does not resolve.
    fn properties_hidden(&mut self, name: &[u8]) -> bool;

    fn resource(&self, category: &[u8], name: &[u8]) -> Option<PdfObject>;
}

struct LoadedForm {
    ops: Rc<[ContentOp]>,
    repeat_cost: usize,
    matrix: Matrix,
    resources: Option<Rc<Scope>>,
    hidden: bool,
}

struct Scope {
    dict: PdfDict,
    fonts: RefCell<HashMap<Vec<u8>, Option<Rc<ResolvedFont>>>>,
}

type ByRef<T> = RefCell<HashMap<IndirectRef, Option<Rc<T>>>>;

struct PageCache {
    fonts: ByRef<ResolvedFont>,
    forms: ByRef<LoadedForm>,
    scopes: ByRef<Scope>,
    categories: ByRef<PdfDict>,
    /// The document's default optional content configuration.
    oc_config: Option<OCConfig>,
}

fn read_once<T>(
    cache: &ByRef<T>,
    r: &IndirectRef,
    read: impl FnOnce() -> Option<T>,
) -> Option<Rc<T>> {
    cache
        .borrow_mut()
        .entry(r.clone())
        .or_insert_with(|| read().map(Rc::new))
        .clone()
}

/// Resources read from a document: a page's `/Resources`, and inside a Form
/// XObject the form's own `/Resources` in front of its caller's.
pub(crate) struct DocResources<'d> {
    doc: &'d PdfDocument,
    /// `/Resources` dictionaries, innermost last.
    scopes: Vec<Rc<Scope>>,
    cache: Rc<PageCache>,
}

impl<'d> DocResources<'d> {
    /// The resources of a page, from its (possibly indirect) `/Resources`.
    pub(crate) fn page(doc: &'d PdfDocument, resources: Option<&PdfObject>) -> Self {
        let oc_config = ocg::read_oc_properties(doc)
            .ok()
            .flatten()
            .and_then(|props| props.default_config);
        let mut page = Self {
            doc,
            scopes: Vec::new(),
            cache: Rc::new(PageCache {
                fonts: RefCell::default(),
                forms: RefCell::default(),
                scopes: RefCell::default(),
                categories: RefCell::default(),
                oc_config,
            }),
        };
        page.scopes = resources.and_then(|o| page.scope(o)).into_iter().collect();
        page
    }

    fn child(&self, form_resources: Option<Rc<Scope>>) -> Self {
        let mut scopes = self.scopes.clone();
        scopes.extend(form_resources);
        Self {
            doc: self.doc,
            scopes,
            cache: Rc::clone(&self.cache),
        }
    }

    fn scope(&self, resources: &PdfObject) -> Option<Rc<Scope>> {
        let read = || {
            Some(Scope {
                dict: resolve_dict(self.doc, resources)?,
                fonts: RefCell::default(),
            })
        };
        match resources {
            PdfObject::Reference(r) => read_once(&self.cache.scopes, r, read),
            _ => read().map(Rc::new),
        }
    }

    /// The font dictionary `r`, loaded once per page.
    fn font_by_ref(&self, r: &IndirectRef) -> Option<Rc<ResolvedFont>> {
        read_once(&self.cache.fonts, r, || match self.doc.resolve(r) {
            Ok(PdfObject::Dict(d)) => Some(load_font(self.doc, &d)),
            _ => None,
        })
    }

    fn ext_gstate_font(&self, ext_gstate: &PdfDict) -> Option<(Rc<ResolvedFont>, f64)> {
        let Some(PdfObject::Array(entry)) = ext_gstate.get(b"Font") else {
            return None;
        };
        let [PdfObject::Reference(font), size] = entry.as_slice() else {
            return None;
        };
        let size = size.as_f64()?;
        Some((self.font_by_ref(font)?, size))
    }

    fn load_form(&self, r: &IndirectRef) -> Option<LoadedForm> {
        let PdfObject::Stream { dict, data } = self.doc.resolve_uncached(r).ok()? else {
            return None;
        };
        if dict.get_name(b"Subtype") != Some(b"Form") {
            return None;
        }
        let decoded = self.doc.decode_stream(&dict, &data).ok()?;
        let ops = parse_content_stream(&decoded).ok()?;
        Some(LoadedForm {
            repeat_cost: repeat_cost(&ops),
            ops: ops.into(),
            matrix: self.form_matrix(&dict).unwrap_or_else(Matrix::identity),
            resources: dict.get(b"Resources").and_then(|o| self.scope(o)),
            hidden: dict.get(b"OC").is_some_and(|oc| self.oc_hidden(oc)),
        })
    }

    fn form_matrix(&self, form: &PdfDict) -> Option<Matrix> {
        let PdfObject::Array(entries) = resolved_without_data(form.get(b"Matrix"), self.doc) else {
            return None;
        };
        let entries: [PdfObject; 6] = entries.try_into().ok()?;
        let [a, b, c, d, e, f] =
            entries.map(|n| resolved_without_data(Some(&n), self.doc).as_f64());
        Some(Matrix {
            a: a?,
            b: b?,
            c: c?,
            d: d?,
            e: e?,
            f: f?,
        })
    }

    /// Whether an `/OC` value is hidden under the default configuration.
    fn oc_hidden(&self, oc: &PdfObject) -> bool {
        match &self.cache.oc_config {
            Some(config) => !ocg::is_oc_visible(oc, self.doc, config),
            None => false,
        }
    }

    fn lookup_in(&self, scope: &Scope, category: &[u8], name: &[u8]) -> Option<PdfObject> {
        match scope.dict.get(category)? {
            PdfObject::Dict(entries) => entries.get(name).cloned(),
            by_ref @ PdfObject::Reference(r) => {
                read_once(&self.cache.categories, r, || resolve_dict(self.doc, by_ref))?
                    .get(name)
                    .cloned()
            }
            _ => None,
        }
    }

    /// The entry `name` in resource category `category`, innermost scope first.
    fn lookup(&self, category: &[u8], name: &[u8]) -> Option<PdfObject> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| self.lookup_in(scope, category, name))
    }
}

impl ContentResources for DocResources<'_> {
    fn font(&mut self, name: &[u8]) -> Option<Rc<ResolvedFont>> {
        self.scopes.iter().rev().find_map(|scope| {
            if let Some(font) = scope.fonts.borrow().get(name) {
                return Some(font.clone());
            }
            let font = match self.lookup_in(scope, b"Font", name)? {
                PdfObject::Reference(r) => self.font_by_ref(&r),
                PdfObject::Dict(d) => Some(Rc::new(load_font(self.doc, &d))),
                _ => None,
            };
            scope.fonts.borrow_mut().insert(name.to_vec(), font.clone());
            Some(font)
        })?
    }

    fn ext_gstate(&mut self, name: &[u8]) -> Option<ExtGState> {
        let dict = resolve_dict(self.doc, &self.lookup(b"ExtGState", name)?)?;
        let entry = |key: &[u8]| resolved_without_data(dict.get(key), self.doc);
        Some(ExtGState {
            font: self.ext_gstate_font(&dict),
            line_width: entry(b"LW").as_f64(),
            line_cap: entry(b"LC").as_i64(),
            line_join: entry(b"LJ").as_i64(),
            miter_limit: entry(b"ML").as_f64(),
            has_soft_mask: match entry(b"SMask") {
                PdfObject::Null => None,
                mask => Some(mask.as_name() != Some(b"None")),
            },
        })
    }

    fn form(&mut self, name: &[u8]) -> Option<FormXObject<'_>> {
        let PdfObject::Reference(id) = self.lookup(b"XObject", name)? else {
            return None;
        };
        let form = read_once(&self.cache.forms, &id, || self.load_form(&id))?;
        Some(FormXObject {
            id,
            ops: Rc::clone(&form.ops),
            repeat_cost: form.repeat_cost,
            matrix: form.matrix,
            resources: Box::new(self.child(form.resources.clone())),
            hidden: form.hidden,
        })
    }

    fn properties_hidden(&mut self, name: &[u8]) -> bool {
        self.lookup(b"Properties", name)
            .is_some_and(|oc| self.oc_hidden(&oc))
    }

    fn resource(&self, category: &[u8], name: &[u8]) -> Option<PdfObject> {
        self.lookup(category, name)
    }
}

fn resolve_dict(doc: &PdfDocument, obj: &PdfObject) -> Option<PdfDict> {
    match obj {
        PdfObject::Dict(d) => Some(d.clone()),
        PdfObject::Reference(r) => match doc.resolve(r) {
            Ok(PdfObject::Dict(d)) => Some(d),
            _ => None,
        },
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Text state parameters (ISO 32000-2 §9.3).
#[derive(Debug, Clone)]
pub(crate) struct TextState {
    /// Character spacing (Tc).
    pub(crate) char_spacing: f64,
    /// Word spacing (Tw).
    pub(crate) word_spacing: f64,
    /// Horizontal scaling (Tz) as a fraction (1.0 = 100%).
    pub(crate) horiz_scaling: f64,
    /// Leading (TL).
    pub(crate) leading: f64,
    /// Resource name the font was selected by; empty for a font an
    /// ExtGState's `/Font` set.
    pub(crate) font_name: Vec<u8>,
    /// The font selected by `Tf` (resolved when `Tf` ran) or by an
    /// ExtGState's `/Font`.
    pub(crate) font: Option<Rc<ResolvedFont>>,
    /// Font size (Tfs).
    pub(crate) font_size: f64,
    /// Text rise (Ts).
    pub(crate) text_rise: f64,
    /// Text rendering mode (Tr).
    pub(crate) render_mode: i64,
}

impl Default for TextState {
    fn default() -> Self {
        Self {
            char_spacing: 0.0,
            word_spacing: 0.0,
            horiz_scaling: 1.0,
            leading: 0.0,
            font_name: Vec::new(),
            font: None,
            font_size: 12.0,
            text_rise: 0.0,
            render_mode: 0,
        }
    }
}

impl TextState {
    pub(crate) fn is_vertical(&self) -> bool {
        self.font.as_ref().is_some_and(|f| f.vertical.is_some())
    }

    fn displacement_scale(&self) -> f64 {
        if self.is_vertical() {
            1.0
        } else {
            self.horiz_scaling
        }
    }

    pub(crate) fn tj_displacement(&self, adjustment: f64) -> f64 {
        -adjustment / 1000.0 * self.font_size * self.displacement_scale()
    }

    pub(crate) fn tj_adjustment(&self, displacement: f64) -> Option<f64> {
        let adjustment = -displacement * 1000.0 / (self.font_size * self.displacement_scale());
        adjustment.is_finite().then_some(adjustment)
    }
}

pub(crate) struct Show<'a> {
    pub(crate) word_spacing: Option<f64>,
    pub(crate) char_spacing: Option<f64>,
    pub(crate) next_line: bool,
    pub(crate) items: &'a [Operand],
    pub(crate) in_array: bool,
}

impl<'a> Show<'a> {
    pub(crate) fn of(op: &'a ContentOp) -> Self {
        let mut show = Self {
            word_spacing: None,
            char_spacing: None,
            next_line: false,
            items: &[],
            in_array: false,
        };
        match (op.operator.as_slice(), op.operands.as_slice()) {
            (b"Tj", [string, ..]) => show.items = std::slice::from_ref(string),
            (b"TJ", [Operand::Array(items), ..]) => {
                show.items = items;
                show.in_array = true;
            }
            (b"'", operands) => {
                show.next_line = true;
                show.items = &operands[..operands.len().min(1)];
            }
            (b"\"", [aw, ac, string, ..]) => {
                show.word_spacing = aw.as_f64();
                show.char_spacing = ac.as_f64();
                show.next_line = true;
                show.items = std::slice::from_ref(string);
            }
            _ => {}
        }
        show
    }
}

/// The part of the graphics state the interpreter tracks.
#[derive(Debug, Clone)]
pub(crate) struct GraphicsState {
    /// Current transformation matrix, user space to the page's default space.
    pub(crate) ctm: Matrix,
    pub(crate) text: TextState,
    pub(crate) stroke: StrokeStyle,
    pub(crate) clip: Clip,
    pub(crate) has_pattern_fill: bool,
    pub(crate) has_soft_mask: bool,
}

impl GraphicsState {
    fn new(ctm: Matrix) -> Self {
        Self {
            ctm,
            text: TextState::default(),
            stroke: StrokeStyle::default(),
            clip: Clip::default(),
            has_pattern_fill: false,
            has_soft_mask: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------

/// One glyph shown by a text-showing operator.
#[derive(Debug)]
pub(crate) struct Glyph<'a> {
    /// Index of the showing operation in its content stream.
    pub(crate) op_index: usize,
    /// Index of the string within a `TJ` array; `None` for `Tj`, `'` and `"`.
    pub(crate) tj_index: Option<usize>,
    /// The code's bytes within that string.
    pub(crate) byte_range: Range<usize>,
    /// The code's bytes.
    pub(crate) bytes: &'a [u8],
    pub(crate) code: u32,
    /// The CID a Type0 font's encoding CMap maps `code` to; `code` itself
    /// for any other font.
    pub(crate) cid: u32,
    /// The font in effect; `None` when `Tf` named no font that resolves.
    pub(crate) font: Option<&'a ResolvedFont>,
    /// Glyph width in glyph space (1/1000 text space units).
    pub(crate) width: f64,
    pub(crate) advance: f64,
    pub(crate) displacement: f64,
    /// Text rendering matrix at the glyph's origin (glyph space × Tfs, Th,
    /// Ts, then Tm and the CTM).
    pub(crate) trm: Matrix,
    /// The glyph box — advance width by the `/FontBBox` height (−0.25…1.0
    /// without one), widened for a Type3 font to hold the whole `/FontBBox`,
    /// and otherwise to 1 em where the file does not give the glyph's width —
    /// through `trm`: lower-left, lower-right, upper-right, upper-left.
    pub(crate) quad: [(f64, f64); 4],
    /// Inside optional content hidden under the default configuration: an
    /// `/OC` marked-content section, or a form whose `/OC` is hidden, at any
    /// level of nesting.
    pub(crate) hidden: bool,
}

pub(crate) struct PaintedPath<'a> {
    pub(crate) path: &'a Path,
    pub(crate) is_filled: bool,
    pub(crate) is_stroked: bool,
    pub(crate) is_clip: bool,
}

/// Why a `Do` naming a Form XObject was not entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormRefusal {
    /// Already [`MAX_FORM_DEPTH`] forms deep.
    Depth,
    /// The form is already being interpreted further out.
    Cycle,
    RepeatLimit,
}

/// Forms nested deeper than this are not entered.
pub(crate) const MAX_FORM_DEPTH: usize = 10;

pub(crate) const MAX_REPEATED_FORM_COST: usize = 1_000_000;

pub(crate) fn repeat_cost(ops: &[ContentOp]) -> usize {
    let shown = |op| {
        let items = Show::of(op).items.iter();
        items
            .map(|item| 1 + item.as_str().map_or(0, <[u8]>::len))
            .sum::<usize>()
    };
    let cost: usize = ops.iter().map(|op| 1 + shown(op)).sum();
    cost.max(1)
}

pub(crate) struct RepeatBudget {
    entered: HashSet<IndirectRef>,
    spent: usize,
    limit: usize,
}

impl RepeatBudget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            entered: HashSet::new(),
            spent: 0,
            limit,
        }
    }

    pub(crate) fn admits(&mut self, xobject: &IndirectRef, repeat_cost: usize) -> bool {
        if self.entered.insert(xobject.clone()) {
            return true;
        }
        if self.spent >= self.limit {
            return false;
        }
        self.spent = self.spent.saturating_add(repeat_cost);
        true
    }
}

/// Receives what the interpreter reports. Every method defaults to nothing.
pub(crate) trait ContentVisitor {
    /// Operation `index` of the current stream, with the state in effect
    /// before it runs.
    fn op(&mut self, _index: usize, _op: &ContentOp, _state: &GraphicsState) {}

    /// A glyph, with the state it is shown in.
    fn glyph(&mut self, _glyph: &Glyph<'_>, _state: &GraphicsState) {}

    fn path(&mut self, _op_index: usize, _path: &PaintedPath<'_>, _state: &GraphicsState) {}

    /// The `Do` at `op_index` enters the form `id`; operations reported until
    /// the matching [`leave_form`](Self::leave_form) are the form's.
    fn enter_form(&mut self, _op_index: usize, _id: &IndirectRef) {}

    fn leave_form(&mut self) {}

    /// The `Do` at `op_index` names a form that is not entered.
    fn form_refused(&mut self, _op_index: usize, _reason: FormRefusal) {}
}

/// Interpreter options.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct InterpretOptions {
    /// Enter Form XObjects named by `Do`.
    pub(crate) enter_forms: bool,
}

// ---------------------------------------------------------------------------
// Interpreter
// ---------------------------------------------------------------------------

/// Interpret `ops` against `resources`, starting from `ctm`.
pub(crate) fn interpret(
    ops: &[ContentOp],
    resources: &mut dyn ContentResources,
    ctm: Matrix,
    options: InterpretOptions,
    visitor: &mut dyn ContentVisitor,
) {
    let mut interpreter = Interpreter {
        gs: GraphicsState::new(ctm),
        gs_stack: Vec::new(),
        stack_floor: 0,
        tm: Matrix::identity(),
        tlm: Matrix::identity(),
        path: Path::default(),
        is_path_clip: false,
        options,
        active_forms: Vec::new(),
        repeats: RepeatBudget::new(MAX_REPEATED_FORM_COST),
        marked_depth: 0,
        hidden_at: None,
        hidden_outside: false,
    };
    interpreter.run(ops, resources, visitor);
}

struct Interpreter {
    gs: GraphicsState,
    gs_stack: Vec<GraphicsState>,
    /// `Q` does not pop below this: the stack depth at which the current
    /// form was entered.
    stack_floor: usize,
    /// Text matrix (Tm).
    tm: Matrix,
    /// Text line matrix (Tlm).
    tlm: Matrix,
    path: Path,
    is_path_clip: bool,
    options: InterpretOptions,
    /// Forms being interpreted, outermost first.
    active_forms: Vec<IndirectRef>,
    repeats: RepeatBudget,
    /// Marked-content sections open in the current stream.
    marked_depth: usize,
    /// The `marked_depth` of the outermost open hidden `/OC` section.
    hidden_at: Option<usize>,
    /// The current stream is drawn from hidden optional content.
    hidden_outside: bool,
}

impl Interpreter {
    fn run(
        &mut self,
        ops: &[ContentOp],
        resources: &mut dyn ContentResources,
        visitor: &mut dyn ContentVisitor,
    ) {
        for (index, op) in ops.iter().enumerate() {
            visitor.op(index, op, &self.gs);
            self.process_op(index, op, resources, visitor);
        }
    }

    fn process_op(
        &mut self,
        index: usize,
        op: &ContentOp,
        resources: &mut dyn ContentResources,
        visitor: &mut dyn ContentVisitor,
    ) {
        let num = |i: usize| op.operands.get(i).and_then(|o| o.as_f64());
        match op.operator.as_slice() {
            b"q" => self.gs_stack.push(self.gs.clone()),
            b"Q" => {
                if self.gs_stack.len() > self.stack_floor
                    && let Some(gs) = self.gs_stack.pop()
                {
                    self.gs = gs;
                }
            }
            b"cm" => {
                if let Some(m) = Matrix::from_operands(&op.operands) {
                    self.gs.ctm = m.concat(&self.gs.ctm);
                }
            }

            b"Tc" => {
                if let Some(v) = num(0) {
                    self.gs.text.char_spacing = v;
                }
            }
            b"Tw" => {
                if let Some(v) = num(0) {
                    self.gs.text.word_spacing = v;
                }
            }
            b"Tz" => {
                if let Some(v) = num(0) {
                    self.gs.text.horiz_scaling = v / 100.0;
                }
            }
            b"TL" => {
                if let Some(v) = num(0) {
                    self.gs.text.leading = v;
                }
            }
            b"Tf" => {
                if op.operands.len() >= 2 {
                    if let Some(name) = op.operands[0].as_name() {
                        self.gs.text.font_name = name.to_vec();
                        self.gs.text.font = resources.font(name);
                    }
                    if let Some(size) = num(1) {
                        self.gs.text.font_size = size;
                    }
                }
            }
            b"Ts" => {
                if let Some(v) = num(0) {
                    self.gs.text.text_rise = v;
                }
            }
            b"gs" => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name())
                    && let Some(ext_gstate) = resources.ext_gstate(name)
                {
                    self.apply_ext_gstate(ext_gstate);
                }
            }
            b"Tr" => {
                if let Some(v) = op.operands.first().and_then(|o| o.as_i64()) {
                    self.gs.text.render_mode = v;
                }
            }

            b"w" | b"J" | b"j" | b"M" => self.gs.stroke.set(op),

            b"sc" | b"scn" => {
                self.gs.has_pattern_fill =
                    op.operands.last().is_some_and(|o| o.as_name().is_some());
            }
            b"cs" | b"g" | b"rg" | b"k" => self.gs.has_pattern_fill = false,

            b"W" | b"W*" => self.is_path_clip = true,

            b"BT" => {
                self.tm = Matrix::identity();
                self.tlm = Matrix::identity();
            }

            b"Td" => {
                if op.operands.len() >= 2 {
                    let tx = num(0).unwrap_or(0.0);
                    let ty = num(1).unwrap_or(0.0);
                    self.move_line(tx, ty);
                }
            }
            b"TD" => {
                if op.operands.len() >= 2 {
                    let tx = num(0).unwrap_or(0.0);
                    let ty = num(1).unwrap_or(0.0);
                    self.gs.text.leading = -ty;
                    self.move_line(tx, ty);
                }
            }
            b"Tm" => {
                if let Some(m) = Matrix::from_operands(&op.operands) {
                    self.tm = m;
                    self.tlm = m;
                }
            }
            b"T*" => self.next_line(),

            b"Tj" | b"TJ" | b"'" | b"\"" => {
                let show = Show::of(op);
                if let Some(aw) = show.word_spacing {
                    self.gs.text.word_spacing = aw;
                }
                if let Some(ac) = show.char_spacing {
                    self.gs.text.char_spacing = ac;
                }
                if show.next_line {
                    self.next_line();
                }
                if show.in_array {
                    self.show_tj_array(show.items, index, visitor);
                } else if let Some(s) = show.items.first().and_then(|o| o.as_str()) {
                    self.show_string(s, index, None, visitor);
                }
            }

            b"BMC" | b"BDC" => {
                self.marked_depth += 1;
                if self.hidden_at.is_none()
                    && op.operator == b"BDC"
                    && op.operands.first().and_then(|o| o.as_name()) == Some(b"OC")
                    && let Some(name) = op.operands.get(1).and_then(|o| o.as_name())
                    && resources.properties_hidden(name)
                {
                    self.hidden_at = Some(self.marked_depth);
                }
            }
            b"EMC" => {
                if self.hidden_at == Some(self.marked_depth) {
                    self.hidden_at = None;
                }
                self.marked_depth = self.marked_depth.saturating_sub(1);
            }

            b"Do" if self.options.enter_forms => {
                if let Some(name) = op.operands.first().and_then(|o| o.as_name()) {
                    self.do_form(name, index, resources, visitor);
                }
            }

            operator => {
                if is_construction(operator) {
                    self.path.construct(index, op, &self.gs.ctm);
                } else if let Some(end) = PathEnd::of(operator) {
                    self.end_path(index, end, visitor);
                }
            }
        }
    }

    fn apply_ext_gstate(&mut self, ext_gstate: ExtGState) {
        if let Some((font, size)) = ext_gstate.font {
            self.gs.text.font_name = Vec::new();
            self.gs.text.font = Some(font);
            self.gs.text.font_size = size;
        }
        let stroke = &mut self.gs.stroke;
        stroke.width = ext_gstate.line_width.or(stroke.width);
        stroke.cap = ext_gstate.line_cap.or(stroke.cap);
        stroke.join = ext_gstate.line_join.or(stroke.join);
        stroke.miter_limit = ext_gstate.miter_limit.or(stroke.miter_limit);
        self.gs.has_soft_mask = ext_gstate.has_soft_mask.unwrap_or(self.gs.has_soft_mask);
    }

    fn end_path(&mut self, op_index: usize, end: PathEnd, visitor: &mut dyn ContentVisitor) {
        let is_clip = std::mem::take(&mut self.is_path_clip);
        self.path.end(&self.gs.ctm, end.closes);
        if !self.path.is_empty() {
            let painted = PaintedPath {
                path: &self.path,
                is_filled: end.is_filled,
                is_stroked: end.is_stroked,
                is_clip,
            };
            visitor.path(op_index, &painted, &self.gs);
            if is_clip {
                self.gs.clip.narrow(&self.path);
            }
        }
        self.path.clear();
    }

    fn move_line(&mut self, tx: f64, ty: f64) {
        self.tlm = Matrix::translate(tx, ty).concat(&self.tlm);
        self.tm = self.tlm;
    }

    fn next_line(&mut self) {
        let tl = self.gs.text.leading;
        self.move_line(0.0, -tl);
    }

    fn do_form(
        &mut self,
        name: &[u8],
        op_index: usize,
        resources: &mut dyn ContentResources,
        visitor: &mut dyn ContentVisitor,
    ) {
        let Some(mut form) = resources.form(name) else {
            return;
        };
        if self.active_forms.contains(&form.id) {
            visitor.form_refused(op_index, FormRefusal::Cycle);
            return;
        }
        if self.active_forms.len() >= MAX_FORM_DEPTH {
            visitor.form_refused(op_index, FormRefusal::Depth);
            return;
        }
        if !self.repeats.admits(&form.id, form.repeat_cost) {
            visitor.form_refused(op_index, FormRefusal::RepeatLimit);
            return;
        }

        let saved_gs = self.gs.clone();
        let saved_stack_len = self.gs_stack.len();
        let saved_floor = self.stack_floor;
        let (saved_tm, saved_tlm) = (self.tm, self.tlm);
        let saved_marked = (self.marked_depth, self.hidden_at, self.hidden_outside);
        let saved_path = std::mem::take(&mut self.path);
        let saved_is_path_clip = std::mem::take(&mut self.is_path_clip);

        self.gs.ctm = form.matrix.concat(&self.gs.ctm);
        self.hidden_outside = self.is_hidden() || form.hidden;
        self.marked_depth = 0;
        self.hidden_at = None;
        self.stack_floor = saved_stack_len;
        self.active_forms.push(form.id.clone());
        visitor.enter_form(op_index, &form.id);

        self.run(&form.ops, form.resources.as_mut(), visitor);

        visitor.leave_form();
        self.active_forms.pop();
        self.gs_stack.truncate(saved_stack_len);
        self.stack_floor = saved_floor;
        self.gs = saved_gs;
        self.tm = saved_tm;
        self.tlm = saved_tlm;
        self.path = saved_path;
        self.is_path_clip = saved_is_path_clip;
        (self.marked_depth, self.hidden_at, self.hidden_outside) = saved_marked;
    }

    fn is_hidden(&self) -> bool {
        self.hidden_outside || self.hidden_at.is_some()
    }

    fn show_string(
        &mut self,
        raw: &[u8],
        op_index: usize,
        tj_index: Option<usize>,
        visitor: &mut dyn ContentVisitor,
    ) {
        let font = self.gs.text.font.clone();
        let font = font.as_deref();
        let encoding = font.and_then(|f| f.encoding.as_ref());
        let is_two_byte = font.map(ResolvedFont::is_two_byte).unwrap_or(false);
        let bbox = font.map_or(DEFAULT_GLYPH_BBOX, |f| f.bbox);

        let tfs = self.gs.text.font_size;
        let tc = self.gs.text.char_spacing;
        let tw = self.gs.text.word_spacing;
        let th = self.gs.text.horiz_scaling;
        let displacement_scale = self.gs.text.displacement_scale();
        let rise = self.gs.text.text_rise;

        let mut i = 0;
        while i < raw.len() {
            let (code, byte_len, cid) = if let Some(encoding) = encoding {
                let c = encoding.next_code(&raw[i..]);
                (c.code, c.len, c.cid)
            } else if is_two_byte && i + 1 < raw.len() {
                let code = ((raw[i] as u32) << 8) | raw[i + 1] as u32;
                (code, 2, code)
            } else {
                (raw[i] as u32, 1, raw[i] as u32)
            };

            let w0 = font.map(|f| f.char_width(cid)).unwrap_or(500.0);
            let vertical = font
                .and_then(|f| f.vertical.as_ref())
                .map(|metrics| metrics.get(cid, w0));
            let mut trm = self.text_rendering_matrix(tfs, th, rise);
            if let Some(v) = vertical {
                trm = Matrix::translate(-v.v_x / 1000.0, -v.v_y / 1000.0).concat(&trm);
            }
            let painted_to = match font {
                Some(f) if bbox.llx == bbox.urx && f.info.widths.leaves_out(cid) => 1000.0,
                _ => bbox.urx,
            };
            let (x0, x1) = (bbox.llx.min(w0).min(0.0), painted_to.max(w0).max(0.0));
            let [x0, y0, x1, y1] = [x0, bbox.lly, x1, bbox.ury].map(|v| v / 1000.0);
            let quad = [
                trm.transform_point(x0, y0),
                trm.transform_point(x1, y0),
                trm.transform_point(x1, y1),
                trm.transform_point(x0, y1),
            ];

            // Glyph displacement (§9.4.4): word spacing applies to code 32.
            let advance = vertical.map_or(w0, |v| v.w1y);
            let mut displacement = (advance / 1000.0 * tfs + tc) * displacement_scale;
            if code == 32 {
                displacement += tw * displacement_scale;
            }

            visitor.glyph(
                &Glyph {
                    op_index,
                    tj_index,
                    byte_range: i..i + byte_len,
                    bytes: &raw[i..i + byte_len],
                    code,
                    cid,
                    font,
                    width: w0,
                    advance,
                    displacement,
                    trm,
                    quad,
                    hidden: self.is_hidden(),
                },
                &self.gs,
            );

            self.advance(displacement);

            i += byte_len;
        }
    }

    fn show_tj_array(
        &mut self,
        items: &[Operand],
        op_index: usize,
        visitor: &mut dyn ContentVisitor,
    ) {
        for (tj_index, item) in items.iter().enumerate() {
            let adjustment = match item {
                Operand::String(s) => {
                    self.show_string(s, op_index, Some(tj_index), visitor);
                    continue;
                }
                Operand::Integer(n) => *n as f64,
                Operand::Real(n) => *n,
                _ => continue,
            };
            self.advance(self.gs.text.tj_displacement(adjustment));
        }
    }

    fn advance(&mut self, displacement: f64) {
        let (tx, ty) = if self.gs.text.is_vertical() {
            (0.0, displacement)
        } else {
            (displacement, 0.0)
        };
        self.tm = Matrix::translate(tx, ty).concat(&self.tm);
    }

    /// Trm = [Tfs×Th 0 0 Tfs 0 Ts] × Tm × CTM (§9.4.4).
    fn text_rendering_matrix(&self, tfs: f64, th: f64, rise: f64) -> Matrix {
        let text_state = Matrix {
            a: tfs * th,
            b: 0.0,
            c: 0.0,
            d: tfs,
            e: 0.0,
            f: rise,
        };
        text_state.concat(&self.tm).concat(&self.gs.ctm)
    }
}

// ---------------------------------------------------------------------------
// Test support
// ---------------------------------------------------------------------------

/// Resources from in-memory maps.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MapResources {
    pub(crate) fonts: HashMap<Vec<u8>, Rc<ResolvedFont>>,
    /// Forms by name: object, operations, `/Matrix`, own fonts (`None` to
    /// inherit the caller's).
    pub(crate) forms: HashMap<Vec<u8>, MapForm>,
    /// `/Properties` names whose optional content is hidden.
    pub(crate) hidden_properties: Vec<Vec<u8>>,
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct MapForm {
    pub(crate) id: IndirectRef,
    pub(crate) ops: Rc<[ContentOp]>,
    pub(crate) matrix: Matrix,
    pub(crate) fonts: Option<HashMap<Vec<u8>, Rc<ResolvedFont>>>,
    pub(crate) hidden: bool,
}

#[cfg(test)]
impl MapForm {
    fn new(obj_num: u32, ops: Vec<ContentOp>) -> Self {
        Self {
            id: IndirectRef {
                obj_num,
                gen_num: 0,
            },
            ops: ops.into(),
            matrix: Matrix::identity(),
            fonts: None,
            hidden: false,
        }
    }
}

#[cfg(test)]
impl ContentResources for MapResources {
    fn font(&mut self, name: &[u8]) -> Option<Rc<ResolvedFont>> {
        self.fonts.get(name).cloned()
    }

    fn ext_gstate(&mut self, _name: &[u8]) -> Option<ExtGState> {
        None
    }

    fn form(&mut self, name: &[u8]) -> Option<FormXObject<'_>> {
        let form = self.forms.get(name)?.clone();
        let mut fonts = self.fonts.clone();
        fonts.extend(form.fonts.unwrap_or_default());
        Some(FormXObject {
            id: form.id,
            repeat_cost: repeat_cost(&form.ops),
            ops: form.ops,
            matrix: form.matrix,
            resources: Box::new(MapResources {
                fonts,
                forms: self.forms.clone(),
                hidden_properties: self.hidden_properties.clone(),
            }),
            hidden: form.hidden,
        })
    }

    fn properties_hidden(&mut self, name: &[u8]) -> bool {
        self.hidden_properties.iter().any(|n| n == name)
    }

    fn resource(&self, _category: &[u8], _name: &[u8]) -> Option<PdfObject> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::content_op as op;
    use crate::font::FontWidths;

    fn int(n: i64) -> Operand {
        Operand::Integer(n)
    }

    fn real(n: f64) -> Operand {
        Operand::Real(n)
    }

    fn name(s: &str) -> Operand {
        Operand::Name(s.as_bytes().to_vec())
    }

    fn string(s: &str) -> Operand {
        Operand::String(s.as_bytes().to_vec())
    }

    fn font(default_width: f64, bbox: Option<[f64; 4]>) -> Rc<ResolvedFont> {
        Rc::new(ResolvedFont {
            info: FontInfo {
                base_font: b"Test".to_vec(),
                subtype: b"Type1".to_vec(),
                encoding: Encoding::WinAnsiEncoding,
                differences: Vec::new(),
                widths: FontWidths::None { default_width },
                to_unicode: None,
                is_standard14: false,
                descriptor: None,
            },
            cmap: None,
            encoding: None,
            ordering: None,
            vertical: None,
            bbox: descriptor_height(bbox),
        })
    }

    fn resources(fonts: &[(&str, Rc<ResolvedFont>)]) -> MapResources {
        MapResources {
            fonts: fonts
                .iter()
                .map(|(n, f)| (n.as_bytes().to_vec(), Rc::clone(f)))
                .collect(),
            forms: HashMap::new(),
            hidden_properties: Vec::new(),
        }
    }

    #[derive(Debug, Clone)]
    struct Seen {
        op_index: usize,
        tj_index: Option<usize>,
        byte_range: Range<usize>,
        code: u32,
        cid: u32,
        displacement: f64,
        quad: [(f64, f64); 4],
        trm_origin: (f64, f64),
        font_size: f64,
        ctm: Matrix,
        render_mode: i64,
        form_depth: usize,
        hidden: bool,
    }

    #[derive(Default)]
    struct Recorder {
        glyphs: Vec<Seen>,
        ops: Vec<(usize, Vec<u8>, Matrix)>,
        depth: usize,
        entered: Vec<(usize, IndirectRef)>,
        refused: Vec<(usize, FormRefusal)>,
        paths: Vec<(usize, Option<Rect>)>,
    }

    impl ContentVisitor for Recorder {
        fn op(&mut self, index: usize, op: &ContentOp, state: &GraphicsState) {
            self.ops.push((index, op.operator.clone(), state.ctm));
        }
        fn glyph(&mut self, g: &Glyph<'_>, state: &GraphicsState) {
            self.glyphs.push(Seen {
                op_index: g.op_index,
                tj_index: g.tj_index,
                byte_range: g.byte_range.clone(),
                code: g.code,
                cid: g.cid,
                displacement: g.displacement,
                quad: g.quad,
                trm_origin: g.trm.transform_point(0.0, 0.0),
                font_size: state.text.font_size,
                ctm: state.ctm,
                render_mode: state.text.render_mode,
                form_depth: self.depth,
                hidden: g.hidden,
            });
        }
        fn path(&mut self, op_index: usize, painted: &PaintedPath<'_>, _state: &GraphicsState) {
            self.paths.push((op_index, painted.path.fill_box()));
        }
        fn enter_form(&mut self, op_index: usize, id: &IndirectRef) {
            self.depth += 1;
            self.entered.push((op_index, id.clone()));
        }
        fn leave_form(&mut self) {
            self.depth -= 1;
        }
        fn form_refused(&mut self, op_index: usize, reason: FormRefusal) {
            self.refused.push((op_index, reason));
        }
    }

    fn run(ops: &[ContentOp], res: &mut MapResources, options: InterpretOptions) -> Recorder {
        let mut rec = Recorder::default();
        interpret(ops, res, Matrix::identity(), options, &mut rec);
        rec
    }

    fn assert_point(actual: (f64, f64), expected: (f64, f64)) {
        assert!(
            (actual.0 - expected.0).abs() < 1e-9 && (actual.1 - expected.1).abs() < 1e-9,
            "{actual:?} != {expected:?}"
        );
    }

    fn assert_quad(actual: [(f64, f64); 4], expected: [(f64, f64); 4]) {
        for (a, e) in actual.into_iter().zip(expected) {
            assert_point(a, e);
        }
    }

    #[test]
    fn tj_with_kerning_under_cm_and_tm_gives_hand_computed_boxes() {
        // Widths 500 and /FontBBox [0 -200 1000 800].
        // 2 0 0 2 10 20 cm  BT /F1 10 Tf 1 0 0 1 5 7 Tm [(AB) -250 (C)] TJ ET
        let f = font(500.0, Some([0.0, -200.0, 1000.0, 800.0]));
        let mut res = resources(&[("F1", f)]);
        let ops = vec![
            op("cm", vec![int(2), int(0), int(0), int(2), int(10), int(20)]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tm", vec![int(1), int(0), int(0), int(1), int(5), int(7)]),
            op(
                "TJ",
                vec![Operand::Array(vec![string("AB"), int(-250), string("C")])],
            ),
            op("ET", vec![]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());

        // Text space: A at x=5, B at 5+5=10, kerning +2.5, C at 17.5;
        // each glyph 5 wide, y from 7-2=5 to 7+8=15. Device = 2·text + (10, 20).
        let quad = |x0: f64| {
            [
                (2.0 * x0 + 10.0, 30.0),
                (2.0 * (x0 + 5.0) + 10.0, 30.0),
                (2.0 * (x0 + 5.0) + 10.0, 50.0),
                (2.0 * x0 + 10.0, 50.0),
            ]
        };
        assert_eq!(rec.glyphs.len(), 3);
        assert_quad(rec.glyphs[0].quad, quad(5.0));
        assert_quad(rec.glyphs[1].quad, quad(10.0));
        assert_quad(rec.glyphs[2].quad, quad(17.5));
        assert_point(rec.glyphs[2].trm_origin, (45.0, 34.0));
    }

    #[test]
    fn glyph_box_without_font_bbox_spans_minus_quarter_to_one_em() {
        // A zero-height /FontBBox is treated as absent.
        for bbox in [None, Some([0.0, 0.0, 0.0, 0.0])] {
            let mut res = resources(&[("F1", font(600.0, bbox))]);
            let ops = vec![
                op("BT", vec![]),
                op("Tf", vec![name("F1"), int(20)]),
                op("Tj", vec![string("A")]),
            ];
            let rec = run(&ops, &mut res, InterpretOptions::default());
            assert_quad(
                rec.glyphs[0].quad,
                [(0.0, -5.0), (12.0, -5.0), (12.0, 20.0), (0.0, 20.0)],
            );
        }
    }

    #[test]
    fn a_font_bbox_given_by_its_other_corners_spans_the_same_height() {
        let mut res = resources(&[("F1", font(500.0, Some([1000.0, 800.0, 0.0, -200.0])))]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("A")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        assert_quad(
            rec.glyphs[0].quad,
            [(0.0, -2.0), (5.0, -2.0), (5.0, 8.0), (0.0, 8.0)],
        );
    }

    #[test]
    fn glyph_box_follows_horizontal_scaling_and_rise_but_not_spacing() {
        // 50 Tz, 3 Ts, 4 Tc: box = 0.6·10·0.5 wide, lifted 3; next glyph
        // starts after (6 + 4)·0.5 = 5.
        let mut res = resources(&[("F1", font(600.0, Some([0.0, 0.0, 600.0, 1000.0])))]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tz", vec![int(50)]),
            op("Ts", vec![int(3)]),
            op("Tc", vec![int(4)]),
            op("Tj", vec![string("AB")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        assert_quad(
            rec.glyphs[0].quad,
            [(0.0, 3.0), (3.0, 3.0), (3.0, 13.0), (0.0, 13.0)],
        );
        assert_point(rec.glyphs[1].quad[0], (5.0, 3.0));
    }

    #[test]
    fn a_glyph_carries_its_displacement_in_text_space() {
        let mut res = resources(&[("F1", font(500.0, None))]);
        let ops = vec![
            op("cm", vec![int(3), int(0), int(0), int(3), int(0), int(0)]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tm", vec![int(2), int(0), int(0), int(2), int(0), int(0)]),
            op("Tc", vec![int(2)]),
            op("Tw", vec![int(3)]),
            op("Tz", vec![int(50)]),
            op("Tj", vec![string("A ")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        let displacements: Vec<f64> = rec.glyphs.iter().map(|g| g.displacement).collect();
        assert_eq!(displacements, [(5.0 + 2.0) / 2.0, (5.0 + 2.0 + 3.0) / 2.0]);
    }

    fn vertical_font() -> Rc<ResolvedFont> {
        let mut font = ResolvedFont::clone(&font(1000.0, None));
        font.vertical = Some(VerticalMetrics::parse(&PdfDict::new()));
        Rc::new(font)
    }

    #[test]
    fn a_vertical_glyph_is_boxed_where_it_is_drawn_and_displaced_along_y() {
        let mut res = resources(&[("F1", vertical_font())]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Td", vec![int(300), int(700)]),
            op("Tj", vec![string("abc")]),
            op("Tc", vec![int(2)]),
            op("Tw", vec![int(3)]),
            op("Tz", vec![int(50)]),
            op("Tj", vec![string("d ")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());

        let origins: Vec<_> = rec.glyphs.iter().map(|g| g.trm_origin).collect();
        for (origin, y) in origins.iter().zip([691.2, 681.2, 671.2]) {
            assert_point(*origin, (295.0, y));
        }
        assert_quad(
            rec.glyphs[0].quad,
            [
                (295.0, 688.7),
                (305.0, 688.7),
                (305.0, 701.2),
                (295.0, 701.2),
            ],
        );
        let displacements: Vec<f64> = rec.glyphs.iter().map(|g| g.displacement).collect();
        assert_eq!(displacements, [-10.0, -10.0, -10.0, -8.0, -5.0]);
    }

    #[test]
    fn a_vertical_tj_adjustment_does_not_take_horizontal_scaling() {
        let state = TextState {
            font: Some(vertical_font()),
            font_size: 10.0,
            horiz_scaling: 0.5,
            ..TextState::default()
        };
        assert_eq!(state.tj_displacement(-700.0), 7.0);
        assert_eq!(state.tj_adjustment(7.0), Some(-700.0));
    }

    #[test]
    fn a_tj_adjustment_moves_by_the_displacement_it_was_made_from() {
        let mut state = TextState {
            font_size: 10.0,
            horiz_scaling: 0.5,
            ..TextState::default()
        };
        assert_eq!(state.tj_adjustment(3.5), Some(-700.0));
        assert_eq!(state.tj_displacement(-700.0), 3.5);
        state.font_size = 0.0;
        assert_eq!(state.tj_adjustment(3.5), None);
    }

    #[test]
    fn q_and_q_restore_ctm_and_text_state_across_text_blocks() {
        let mut res = resources(&[("F1", font(500.0, None)), ("F2", font(1000.0, None))]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tc", vec![int(1)]),
            op("ET", vec![]),
            op("q", vec![]),
            op("cm", vec![int(3), int(0), int(0), int(3), int(0), int(0)]),
            op("BT", vec![]),
            op("Tf", vec![name("F2"), int(20)]),
            op("Tc", vec![int(9)]),
            op("Tr", vec![int(3)]),
            op("Tj", vec![string("A")]),
            op("ET", vec![]),
            op("Q", vec![]),
            op("BT", vec![]),
            op("Tj", vec![string("AB")]),
            op("ET", vec![]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        assert_eq!(rec.glyphs.len(), 3);
        assert_eq!(rec.glyphs[0].font_size, 20.0);
        assert_eq!(rec.glyphs[0].ctm.a, 3.0);
        assert_eq!(rec.glyphs[0].render_mode, 3);
        // After Q: F1 at 10, Tc 1, identity CTM, Tr 0.
        assert_eq!(rec.glyphs[1].font_size, 10.0);
        assert_eq!(rec.glyphs[1].ctm.a, 1.0);
        assert_eq!(rec.glyphs[1].render_mode, 0);
        assert_point(rec.glyphs[2].trm_origin, (6.0, 0.0)); // 0.5·10 + 1
    }

    #[test]
    fn t_star_and_quote_move_down_by_the_current_leading() {
        let mut res = resources(&[("F1", font(500.0, None))]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Td", vec![int(100), int(500)]),
            op("TL", vec![int(17)]),
            op("T*", vec![]),
            op("Tj", vec![string("A")]),
            op("TL", vec![real(4.5)]),
            op("'", vec![string("B")]),
            op("TD", vec![int(0), int(-30)]),
            op("T*", vec![]),
            op("Tj", vec![string("C")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        assert_point(rec.glyphs[0].trm_origin, (100.0, 483.0));
        assert_point(rec.glyphs[1].trm_origin, (100.0, 478.5));
        // TD sets TL to 30: down 30, then T* down 30 more.
        assert_point(rec.glyphs[2].trm_origin, (100.0, 418.5));
    }

    #[test]
    fn each_glyph_traces_to_its_operation_and_tj_element() {
        let mut res = resources(&[("F1", font(500.0, None))]);
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("ab")]),
            op(
                "TJ",
                vec![Operand::Array(vec![
                    string("c"),
                    int(100),
                    string("de"),
                    real(-5.0),
                ])],
            ),
            op("\"", vec![int(1), int(2), string("f")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        let trace: Vec<_> = rec
            .glyphs
            .iter()
            .map(|g| {
                let c = char::from_u32(g.code).unwrap();
                (g.op_index, g.tj_index, g.byte_range.clone(), c)
            })
            .collect();
        assert_eq!(
            trace,
            vec![
                (2, None, 0..1, 'a'),
                (2, None, 1..2, 'b'),
                (3, Some(0), 0..1, 'c'),
                (3, Some(2), 0..1, 'd'),
                (3, Some(2), 1..2, 'e'),
                (4, None, 0..1, 'f'),
            ]
        );
    }

    #[test]
    fn op_reports_the_state_before_the_operation_runs() {
        let mut res = MapResources::default();
        let ops = vec![
            op("cm", vec![int(2), int(0), int(0), int(2), int(0), int(0)]),
            op("n", vec![]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions::default());
        assert_eq!(rec.ops[0].2.a, 1.0);
        assert_eq!(rec.ops[1].2.a, 2.0);
    }

    fn form_resources(
        form_ops: Vec<ContentOp>,
        matrix: Matrix,
        own_fonts: Option<&[(&str, Rc<ResolvedFont>)]>,
    ) -> MapResources {
        let mut res = resources(&[("F1", font(500.0, None))]);
        res.forms.insert(
            b"Fm".to_vec(),
            MapForm {
                matrix,
                fonts: own_fonts.map(|fs| {
                    fs.iter()
                        .map(|(n, f)| (n.as_bytes().to_vec(), Rc::clone(f)))
                        .collect()
                }),
                ..MapForm::new(7, form_ops)
            },
        );
        res
    }

    #[test]
    fn forms_are_not_entered_by_default() {
        let mut res = form_resources(
            vec![op("BT", vec![]), op("Tj", vec![string("x")])],
            Matrix::identity(),
            None,
        );
        let rec = run(
            &[op("Do", vec![name("Fm")])],
            &mut res,
            InterpretOptions::default(),
        );
        assert!(rec.glyphs.is_empty());
        assert!(rec.entered.is_empty());
    }

    #[test]
    fn entered_form_applies_its_matrix_and_resolves_names_in_its_own_resources() {
        // The form's /F1 is 1000 wide; the page's is 500.
        let mut res = form_resources(
            vec![
                op("BT", vec![]),
                op("Tf", vec![name("F1"), int(10)]),
                op("Tj", vec![string("xy")]),
                op("ET", vec![]),
            ],
            Matrix {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 100.0,
                f: 200.0,
            },
            Some(&[("F1", font(1000.0, None))]),
        );
        let ops = vec![
            op("cm", vec![int(2), int(0), int(0), int(2), int(0), int(0)]),
            op("Do", vec![name("Fm")]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("z")]),
        ];
        let options = InterpretOptions { enter_forms: true };
        let rec = run(&ops, &mut res, options);

        assert_eq!(
            rec.entered,
            vec![(
                1,
                IndirectRef {
                    obj_num: 7,
                    gen_num: 0
                }
            )]
        );
        assert_eq!(rec.glyphs.len(), 3);
        // Form space → ×2 after translating by (100, 200).
        assert_point(rec.glyphs[0].trm_origin, (200.0, 400.0));
        assert_point(rec.glyphs[1].trm_origin, (220.0, 400.0)); // 1000 wide at 10
        assert_eq!((rec.glyphs[0].op_index, rec.glyphs[0].form_depth), (2, 1));
        // Back on the page: the page's F1, no form matrix.
        assert_eq!(rec.glyphs[2].form_depth, 0);
        assert_point(rec.glyphs[2].quad[1], (10.0, -5.0));
    }

    #[test]
    fn form_inherits_the_callers_text_state_and_cannot_pop_it() {
        // The form shows text with no Tf, and its stray Q must not restore
        // the page's q.
        let mut res = form_resources(
            vec![
                op("Q", vec![]),
                op("BT", vec![]),
                op("Tj", vec![string("x")]),
                op("ET", vec![]),
            ],
            Matrix::identity(),
            None,
        );
        let ops = vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(30)]),
            op("ET", vec![]),
            op("q", vec![]),
            op("cm", vec![int(2), int(0), int(0), int(2), int(0), int(0)]),
            op("Do", vec![name("Fm")]),
            op("BT", vec![]),
            op("Tj", vec![string("y")]),
        ];
        let rec = run(&ops, &mut res, InterpretOptions { enter_forms: true });
        assert_eq!(rec.glyphs.len(), 2);
        assert_eq!(rec.glyphs[0].font_size, 30.0);
        assert_eq!(rec.glyphs[0].ctm.a, 2.0);
        assert_eq!(rec.glyphs[1].ctm.a, 2.0);
    }

    #[test]
    fn a_form_that_draws_itself_is_refused_as_a_cycle() {
        let mut res = form_resources(vec![op("Do", vec![name("Fm")])], Matrix::identity(), None);
        let rec = run(
            &[op("Do", vec![name("Fm")])],
            &mut res,
            InterpretOptions { enter_forms: true },
        );
        assert_eq!(rec.entered.len(), 1);
        assert_eq!(rec.refused, vec![(0, FormRefusal::Cycle)]);
    }

    #[test]
    fn forms_nested_past_the_depth_limit_are_refused() {
        // F0 draws F1 draws … each a distinct object.
        let mut res = MapResources::default();
        let total = MAX_FORM_DEPTH + 2;
        for i in 0..total {
            res.forms.insert(
                format!("F{i}").into_bytes(),
                MapForm::new(
                    100 + i as u32,
                    vec![op("Do", vec![name(&format!("F{}", i + 1))])],
                ),
            );
        }
        let rec = run(
            &[op("Do", vec![name("F0")])],
            &mut res,
            InterpretOptions { enter_forms: true },
        );
        assert_eq!(rec.entered.len(), MAX_FORM_DEPTH);
        assert_eq!(rec.refused, vec![(0, FormRefusal::Depth)]);
    }

    fn form_id(obj_num: u32) -> IndirectRef {
        IndirectRef {
            obj_num,
            gen_num: 0,
        }
    }

    #[test]
    fn a_first_run_is_free_however_large_the_form() {
        let mut repeats = RepeatBudget::new(MAX_REPEATED_FORM_COST);
        assert!(repeats.admits(&form_id(1), MAX_REPEATED_FORM_COST + 1));
        assert!(repeats.admits(&form_id(2), 1));
        assert!(repeats.admits(&form_id(2), 1));
    }

    #[test]
    fn a_repeat_is_admitted_until_the_limit_is_spent() {
        let mut repeats = RepeatBudget::new(MAX_REPEATED_FORM_COST);
        repeats.admits(&form_id(1), 1);
        repeats.admits(&form_id(2), 1);
        assert!(repeats.admits(&form_id(1), MAX_REPEATED_FORM_COST - 1));
        assert!(repeats.admits(&form_id(2), 1));
        assert!(!repeats.admits(&form_id(2), 1));
        assert!(repeats.admits(&form_id(3), 1));
    }

    #[test]
    fn a_repeat_costs_its_operations_and_the_items_and_bytes_it_shows() {
        let cost = |content: &[u8]| repeat_cost(&parse_content_stream(content).unwrap());
        assert_eq!(
            cost(b"(abc) Tj [(de) -5 (f)] TJ (gh) ' 1 2 (i) \""),
            4 + 6 + 9
        );
        assert_eq!(cost(b"[1 2 3] TJ"), 1 + 3);
        assert_eq!(cost(b"/Name gs (not shown) Do"), 2);
        assert_eq!(cost(b""), 1);
    }

    #[test]
    fn a_repeat_past_the_limit_is_refused_and_a_new_form_is_entered() {
        let mut res = MapResources::default();
        for (obj_num, form, ops) in [(7, "Half", MAX_REPEATED_FORM_COST / 2), (8, "New", 1)] {
            let form_ops = vec![op("n", vec![]); ops];
            res.forms
                .insert(form.as_bytes().to_vec(), MapForm::new(obj_num, form_ops));
        }
        let page = ["Half", "Half", "Half", "Half", "New"].map(|n| op("Do", vec![name(n)]));
        let rec = run(&page, &mut res, InterpretOptions { enter_forms: true });
        let entered: Vec<usize> = rec.entered.iter().map(|(index, _)| *index).collect();
        assert_eq!(entered, [0, 1, 2, 4]);
        assert_eq!(rec.refused, vec![(3, FormRefusal::RepeatLimit)]);
    }

    /// A one-page document: `page_resources` is the page's `/Resources`,
    /// `content` its content stream, and `objects` are numbered from 4.
    fn document(page_resources: &str, content: &str, objects: &[&str]) -> PdfDocument {
        // `dict` is a whole dictionary, or empty.
        let stream = |body: &str, dict: &str| {
            let dict = dict.trim();
            let entries = dict
                .strip_prefix("<<")
                .and_then(|d| d.strip_suffix(">>"))
                .unwrap_or(dict);
            format!(
                "<< {entries} /Length {} >>\nstream\n{body}\nendstream",
                body.len()
            )
        };
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 600] /Resources {page_resources} /Contents {} 0 R >>",
                objects.len() + 4
            ),
        ];
        bodies.extend(objects.iter().map(|o| match o.split_once("\nSTREAM ") {
            Some((dict, body)) => stream(body, dict),
            None => o.to_string(),
        }));
        bodies.push(stream(content, ""));

        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref_at = out.len();
        out.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes(),
        );
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
                bodies.len() + 1
            )
            .as_bytes(),
        );
        PdfDocument::from_bytes(out).unwrap()
    }

    /// Runs the page's content stream against its resources.
    fn run_document(doc: &PdfDocument, options: InterpretOptions) -> Recorder {
        let page = crate::page::get_page(doc, 0).unwrap();
        let content = match &page.contents_ref {
            Some(PdfObject::Reference(r)) => match doc.resolve(r).unwrap() {
                PdfObject::Stream { dict, data } => doc.decode_stream(&dict, &data).unwrap(),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        };
        let ops = parse_content_stream(&content).unwrap();
        let mut res = DocResources::page(doc, page.resources_ref.as_deref());
        let mut rec = Recorder::default();
        interpret(&ops, &mut res, Matrix::identity(), options, &mut rec);
        rec
    }

    const DESCRIPTOR: &str =
        "<< /Type /FontDescriptor /FontName /Test /Flags 32 /FontBBox [0 -200 1000 800] >>";

    #[test]
    fn an_indirect_font_descriptor_gives_the_glyph_box_its_height() {
        let doc = document(
            "<< /Font << /F1 5 0 R >> >>",
            "BT /F1 10 Tf (A) Tj ET",
            &[
                DESCRIPTOR,
                "<< /Type /Font /Subtype /Type1 /BaseFont /Test /FirstChar 65 /LastChar 65 /Widths [500] /FontDescriptor 4 0 R >>",
            ],
        );
        let rec = run_document(&doc, InterpretOptions::default());
        assert_quad(
            rec.glyphs[0].quad,
            [(0.0, -2.0), (5.0, -2.0), (5.0, 8.0), (0.0, 8.0)],
        );
    }

    /// The box of `(A)` shown at 10 pt from (72, 700) in the font `objects`
    /// starts with, object 4.
    fn glyph_box(objects: &[&str]) -> [f64; 4] {
        let doc = document(
            "<< /Font << /F1 4 0 R >> >>",
            "BT /F1 10 Tf 72 700 Td (A) Tj ET",
            objects,
        );
        let quad = run_document(&doc, InterpretOptions::default()).glyphs[0].quad;
        let [(x0, y0), _, (x1, y1), _] = quad;
        assert_quad(quad, [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
        [x0, y0, x1, y1].map(|v| (v * 1e6).round() / 1e6)
    }

    #[test]
    fn the_box_of_a_code_outside_widths_is_at_least_one_em_wide() {
        let font = |entries: &str| {
            glyph_box(&[&format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Test {entries} >>"
            )])
        };
        let missing = |width: &str| {
            format!(
                "/FirstChar 66 /Widths [500] /FontDescriptor \
                 << /Type /FontDescriptor /FontName /Test /Flags 32 /MissingWidth {width} >>"
            )
        };
        for (entries, expected) in [
            (
                "/FirstChar 66 /Widths [500]".to_string(),
                [72.0, 697.5, 82.0, 710.0],
            ),
            // Past the end of /Widths.
            (
                "/FirstChar 64 /Widths [500]".to_string(),
                [72.0, 697.5, 82.0, 710.0],
            ),
            (missing("300"), [72.0, 697.5, 82.0, 710.0]),
            (missing("1500"), [72.0, 697.5, 87.0, 710.0]),
            // A width /Widths gives, 0 included, is the box's.
            (
                "/FirstChar 65 /Widths [0]".to_string(),
                [72.0, 697.5, 72.0, 710.0],
            ),
        ] {
            assert_eq!(font(&entries), expected, "{entries}");
        }
    }

    #[test]
    fn without_widths_only_a_standard_14_glyph_box_is_its_advance() {
        for (base_font, right) in [("Helvetica", 78.67), ("Arial", 82.0)] {
            let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} >>");
            assert_eq!(
                glyph_box(&[&font]),
                [72.0, 697.5, right, 710.0],
                "{base_font}"
            );
        }
    }

    #[test]
    fn the_box_of_a_type3_code_outside_widths_is_the_font_bbox() {
        for (bbox, expected) in [
            ("/FontBBox [0 0 50 50]", [72.0, 700.0, 77.0, 705.0]),
            ("/FontBBox [0 0 0 0]", [72.0, 697.5, 82.0, 710.0]),
            ("", [72.0, 697.5, 82.0, 710.0]),
            // No width: 1 em.
            ("/FontBBox [0 0 0 50]", [72.0, 700.0, 82.0, 705.0]),
        ] {
            let font = format!(
                "<< /Type /Font /Subtype /Type3 /CharProcs << >> /FontMatrix [0.01 0 0 0.01 0 0] \
                 {bbox} /FirstChar 66 /LastChar 66 /Widths [50] >>"
            );
            assert_eq!(glyph_box(&[&font]), expected, "{bbox}");
        }
    }

    fn type3_box(entries: &str, objects_from_5: &[&str]) -> [f64; 4] {
        let font = format!(
            "<< /Type /Font /Subtype /Type3 /CharProcs << >> /FirstChar 65 /LastChar 65 /Widths [50] {entries} >>"
        );
        let mut objects = vec![font.as_str()];
        objects.extend(objects_from_5);
        glyph_box(&objects)
    }

    #[test]
    fn a_type3_glyph_box_is_the_font_bbox_through_the_font_matrix() {
        for (entries, expected) in [
            (
                "/FontMatrix [0.01 0 0 0.01 0 0] /FontBBox [0 0 50 50]",
                [72.0, 700.0, 77.0, 705.0],
            ),
            (
                "/FontMatrix [0.01 0 0 -0.01 0 0] /FontBBox [0 0 50 50]",
                [72.0, 695.0, 77.0, 700.0],
            ),
            (
                "/FontMatrix [-0.01 0 0 0.01 0 0] /FontBBox [0 0 50 50]",
                [67.0, 700.0, 72.0, 705.0],
            ),
            (
                "/FontMatrix [0.01 0 0.005 0.01 0 0] /FontBBox [0 0 50 50]",
                [72.0, 700.0, 79.5, 705.0],
            ),
            (
                "/FontMatrix [0.01 -0.005 0 0.01 0 0] /FontBBox [0 0 50 50]",
                [72.0, 697.5, 77.0, 705.0],
            ),
            (
                "/FontMatrix [-0.01 0 0 0.01 0 0] /FontBBox [10 0 20 50]",
                [67.0, 700.0, 72.0, 705.0],
            ),
            (
                "/FontMatrix [0.01 0 0 0.01 0.1 -0.2] /FontBBox [0 0 50 50]",
                [72.0, 698.0, 78.0, 703.0],
            ),
            (
                "/FontMatrix [0.01 0 0 0.01 0 0] /FontBBox [-10 -10 80 50]",
                [71.0, 699.0, 80.0, 705.0],
            ),
            (
                "/FontMatrix [0.01 0 0 0.01 0 0] /FontBBox [10 0 20 50]",
                [72.0, 700.0, 77.0, 705.0],
            ),
            ("/FontBBox [0 0 500 500]", [72.0, 700.0, 77.0, 705.0]),
        ] {
            assert_eq!(type3_box(entries, &[]), expected, "{entries}");
        }
    }

    #[test]
    fn a_type3_font_bbox_without_height_gives_the_default_height() {
        for bbox in ["/FontBBox [0 0 0 0]", "", "/FontBBox [0 0 50]"] {
            let entries = format!("/FontMatrix [0.01 0 0 0.01 0 0] {bbox}");
            assert_eq!(
                type3_box(&entries, &[]),
                [72.0, 697.5, 77.0, 710.0],
                "{bbox}"
            );
        }
    }

    #[test]
    fn an_indirect_type3_font_bbox_and_its_indirect_elements_are_read() {
        for objects in [["[0 0 50 50]", "null"], ["[0 0 50 6 0 R]", "50"]] {
            assert_eq!(
                type3_box("/FontMatrix [0.01 0 0 0.01 0 0] /FontBBox 5 0 R", &objects),
                [72.0, 700.0, 77.0, 705.0],
                "{objects:?}"
            );
        }
    }

    #[test]
    fn a_type3_font_without_a_usable_font_bbox_takes_its_descriptors_through_the_font_matrix() {
        for (bbox, bottom) in [
            ("", 698.0),
            ("/FontBBox [0 0 0 0]", 698.0),
            ("/FontBBox [0 0 50 50]", 700.0),
        ] {
            let entries = format!(
                "/FontMatrix [0.01 0 0 0.01 0 0] {bbox} /FontDescriptor \
                 << /Type /FontDescriptor /FontName /Test /Flags 4 /FontBBox [0 -20 50 50] >>"
            );
            assert_eq!(
                type3_box(&entries, &[]),
                [72.0, bottom, 77.0, 705.0],
                "{bbox}"
            );
        }
    }

    #[test]
    fn a_type0_font_takes_the_descendants_descriptor_and_widths() {
        let doc = document(
            "<< /Font << /F1 6 0 R >> >>",
            "BT /F1 10 Tf <0041> Tj ET",
            &[
                DESCRIPTOR,
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 700 /FontDescriptor 4 0 R >>",
                "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H /DescendantFonts [5 0 R] >>",
            ],
        );
        let rec = run_document(&doc, InterpretOptions::default());
        assert_eq!(rec.glyphs.len(), 1);
        assert_eq!(rec.glyphs[0].code, 0x41);
        assert_quad(
            rec.glyphs[0].quad,
            [(0.0, -2.0), (7.0, -2.0), (7.0, 8.0), (0.0, 8.0)],
        );
    }

    #[test]
    fn a_type0_glyph_carries_the_cid_its_embedded_cmap_maps_the_code_to() {
        // <0041> is CID 300, 2000 units wide: the box spans 20 at 10 pt.
        let doc = document(
            "<< /Font << /F1 6 0 R >> >>",
            "BT /F1 10 Tf <0041> Tj ET",
            &[
                "<< /Type /CMap >>\nSTREAM 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 begincidchar <0041> 300 endcidchar",
                "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test /CIDSystemInfo << /Registry (Adobe) /Ordering (Test) /Supplement 0 >> /W [65 [500] 300 [2000]] >>",
                "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding 4 0 R /DescendantFonts [5 0 R] >>",
            ],
        );
        let rec = run_document(&doc, InterpretOptions::default());
        assert_eq!((rec.glyphs[0].code, rec.glyphs[0].cid), (0x41, 300));
        assert_point(rec.glyphs[0].quad[1], (20.0, -2.5));
    }

    #[test]
    fn document_forms_resolve_names_in_their_own_resources_then_the_callers() {
        // The page's /F1 is 1000 wide. /Fm names its own /F1, 500 wide, and
        // draws /Fn, which only the page names; /Fn has no /Resources, so it
        // runs in /Fm's scope. /Im is an image and is not entered.
        let doc = document(
            "<< /Font << /F1 4 0 R >> /XObject << /Fm 6 0 R /Fn 7 0 R /Im 8 0 R >> >>",
            "BT /F1 10 Tf (A) Tj ET /Fm Do /Im Do",
            &[
                "<< /Type /Font /Subtype /Type1 /BaseFont /Wide /FirstChar 65 /LastChar 65 /Widths [1000] >>",
                "<< /Type /Font /Subtype /Type1 /BaseFont /Narrow /FirstChar 65 /LastChar 65 /Widths [500] >>",
                "<< /Type /XObject /Subtype /Form /BBox [0 0 600 600] /Matrix [1 0 0 1 100 0] /Resources << /Font << /F1 5 0 R >> >> >>\nSTREAM BT /F1 10 Tf (A) Tj ET /Fn Do",
                "<< /Type /XObject /Subtype /Form /BBox [0 0 600 600] /Matrix [1 0 0 1 0 50] >>\nSTREAM BT /F1 10 Tf (A) Tj ET",
                "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 >>\nSTREAM x",
            ],
        );
        let rec = run_document(&doc, InterpretOptions { enter_forms: true });

        let ids: Vec<u32> = rec.entered.iter().map(|(_, id)| id.obj_num).collect();
        assert_eq!(ids, vec![6, 7]);
        let widths: Vec<f64> = rec
            .glyphs
            .iter()
            .map(|g| g.quad[1].0 - g.quad[0].0)
            .collect();
        assert_eq!(widths, vec![10.0, 5.0, 5.0]);
        assert_point(rec.glyphs[1].quad[0], (100.0, -2.5));
        assert_point(rec.glyphs[2].quad[0], (100.0, 47.5));
    }

    #[test]
    fn forms_that_share_a_resources_object_share_what_is_read_from_it() {
        let doc = document(
            "<< /XObject << /A 4 0 R /B 5 0 R >> >>",
            "",
            &[
                "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources 6 0 R >>\nSTREAM n",
                "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources 6 0 R >>\nSTREAM n",
                "<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
            ],
        );
        let page = crate::page::get_page(&doc, 0).unwrap();
        let mut res = DocResources::page(&doc, page.resources_ref.as_deref());
        let in_a = res.form(b"A").unwrap().resources.font(b"F1").unwrap();
        let in_b = res.form(b"B").unwrap().resources.font(b"F1").unwrap();
        assert!(Rc::ptr_eq(&in_a, &in_b));
    }

    #[test]
    fn a_form_is_read_once_for_the_page_and_the_forms_inside_it() {
        let doc = document(
            "<< /XObject << /Fm 4 0 R >> >>",
            "",
            &["<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] >>\nSTREAM /Fm Do"],
        );
        let page = crate::page::get_page(&doc, 0).unwrap();
        let mut res = DocResources::page(&doc, page.resources_ref.as_deref());
        let first = Rc::clone(&res.form(b"Fm").unwrap().ops);
        let mut again = res.form(b"Fm").unwrap();
        assert!(Rc::ptr_eq(&first, &again.ops));
        let inside = again.resources.form(b"Fm").unwrap();
        assert!(Rc::ptr_eq(&first, &inside.ops));
    }

    #[test]
    fn a_path_begun_in_a_form_or_before_it_does_not_cross_its_edge() {
        let form_ops = vec![
            op("l", vec![int(90), int(90)]),
            op("S", vec![]),
            op("m", vec![int(80), int(80)]),
            op("l", vec![int(70), int(70)]),
        ];
        let ops = [
            op("m", vec![int(10), int(10)]),
            op("l", vec![int(20), int(20)]),
            op("Do", vec![name("Fm")]),
            op("f", vec![]),
        ];
        let options = InterpretOptions { enter_forms: true };
        let mut res = form_resources(form_ops, Matrix::identity(), None);
        let rec = run(&ops, &mut res, options);
        let boxes: Vec<_> = rec
            .paths
            .iter()
            .map(|(index, b)| (*index, b.map(|b| [b.llx, b.lly, b.urx, b.ury])))
            .collect();
        assert_eq!(boxes, [(1, None), (3, Some([10.0, 10.0, 20.0, 20.0]))]);
    }

    // ---- optional content ---------------------------------------------------

    fn hidden_flags(rec: &Recorder) -> Vec<bool> {
        rec.glyphs.iter().map(|g| g.hidden).collect()
    }

    fn bdc_oc(n: &str) -> ContentOp {
        op("BDC", vec![name("OC"), name(n)])
    }

    /// Resources with `/F1` and `/Off` naming hidden optional content.
    fn oc_resources() -> MapResources {
        let mut res = resources(&[("F1", font(500.0, None))]);
        res.hidden_properties.push(b"Off".to_vec());
        res
    }

    #[test]
    fn glyphs_in_hidden_optional_content_are_reported_and_flagged() {
        // (a) in /Off; (b) in /On nested in /Off; (c) after /Span BMC … EMC
        // still in /Off; (d) after the matching EMC; (e) in /On only.
        let ops = [
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            bdc_oc("Off"),
            op("Tj", vec![string("a")]),
            bdc_oc("On"),
            op("Tj", vec![string("b")]),
            op("EMC", vec![]),
            op("BMC", vec![name("Span")]),
            op("EMC", vec![]),
            op("Tj", vec![string("c")]),
            op("EMC", vec![]),
            op("Tj", vec![string("d")]),
            bdc_oc("On"),
            op("Tj", vec![string("e")]),
            op("EMC", vec![]),
        ];
        let rec = run(&ops, &mut oc_resources(), InterpretOptions::default());
        assert_eq!(hidden_flags(&rec), [true, true, true, false, false]);
    }

    #[test]
    fn a_hidden_section_nested_in_a_visible_one_ends_at_its_own_emc() {
        let ops = [
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            bdc_oc("On"),
            bdc_oc("Off"),
            op("Tj", vec![string("a")]),
            op("EMC", vec![]),
            op("Tj", vec![string("b")]),
            op("EMC", vec![]),
        ];
        let rec = run(&ops, &mut oc_resources(), InterpretOptions::default());
        assert_eq!(hidden_flags(&rec), [true, false]);
    }

    #[test]
    fn hidden_optional_content_still_changes_the_state() {
        // ISO 32000-1 §8.11.3.1: cm inside a hidden section still applies.
        let ops = [
            bdc_oc("Off"),
            op("cm", vec![int(1), int(0), int(0), int(1), int(50), int(0)]),
            op("EMC", vec![]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("a")]),
        ];
        let rec = run(&ops, &mut oc_resources(), InterpretOptions::default());
        assert_point(rec.glyphs[0].trm_origin, (50.0, 0.0));
        assert_eq!(hidden_flags(&rec), [false]);
    }

    fn tj_form(hidden: bool, form_ops: Vec<ContentOp>) -> MapResources {
        let mut res = form_resources(form_ops, Matrix::identity(), None);
        res.hidden_properties.push(b"Off".to_vec());
        res.forms.get_mut(&b"Fm"[..]).unwrap().hidden = hidden;
        res
    }

    fn form_tj() -> Vec<ContentOp> {
        vec![
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("x")]),
        ]
    }

    #[test]
    fn a_form_whose_oc_is_hidden_reports_its_glyphs_hidden() {
        let options = InterpretOptions { enter_forms: true };
        let ops = [
            op("Do", vec![name("Fm")]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("y")]),
        ];
        let rec = run(&ops, &mut tj_form(true, form_tj()), options);
        assert_eq!(hidden_flags(&rec), [true, false]);
        let rec = run(&ops, &mut tj_form(false, form_tj()), options);
        assert_eq!(hidden_flags(&rec), [false, false]);
    }

    #[test]
    fn a_form_drawn_inside_a_hidden_section_is_hidden() {
        let options = InterpretOptions { enter_forms: true };
        let ops = [bdc_oc("Off"), op("Do", vec![name("Fm")]), op("EMC", vec![])];
        let rec = run(&ops, &mut tj_form(false, form_tj()), options);
        assert_eq!(hidden_flags(&rec), [true]);
    }

    #[test]
    fn a_hidden_section_left_open_in_a_form_stays_in_the_form() {
        let options = InterpretOptions { enter_forms: true };
        let mut form_ops = vec![bdc_oc("Off")];
        form_ops.extend(form_tj());
        let ops = [
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Do", vec![name("Fm")]),
            op("Tj", vec![string("y")]),
        ];
        let rec = run(&ops, &mut tj_form(false, form_ops), options);
        assert_eq!(hidden_flags(&rec), [true, false]);
    }

    #[test]
    fn an_emc_in_a_form_does_not_close_the_callers_hidden_section() {
        let options = InterpretOptions { enter_forms: true };
        let ops = [
            bdc_oc("Off"),
            op("Do", vec![name("Fm")]),
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            op("Tj", vec![string("y")]),
            op("EMC", vec![]),
        ];
        let rec = run(&ops, &mut tj_form(false, vec![op("EMC", vec![])]), options);
        assert_eq!(hidden_flags(&rec), [true]);
    }

    #[test]
    fn a_hidden_section_nested_in_a_hidden_one_does_not_end_the_outer() {
        let ops = [
            op("BT", vec![]),
            op("Tf", vec![name("F1"), int(10)]),
            bdc_oc("Off"),
            bdc_oc("Off"),
            op("Tj", vec![string("a")]),
            op("EMC", vec![]),
            op("Tj", vec![string("b")]),
            op("EMC", vec![]),
            op("Tj", vec![string("c")]),
        ];
        let rec = run(&ops, &mut oc_resources(), InterpretOptions::default());
        assert_eq!(hidden_flags(&rec), [true, true, false]);
    }

    /// A one-page document: OCG 5 OFF in `/D`, the page's `/Properties`
    /// maps `/L` to it, and `/Fm` is a form (object 6) with `form_dict`
    /// entries showing `(x)` in `/F1` (object 4).
    fn oc_document(form_dict: &str) -> PdfDocument {
        let form = "BT /F1 10 Tf (x) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R] /D << /OFF [5 0 R] >> >> >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << /Font << /F1 4 0 R >> /Properties << /L 5 0 R >> /XObject << /Fm 6 0 R >> >> >>".to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            "<< /Type /OCG /Name (L) >>".to_string(),
            format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] {form_dict} /Length {} >>\nstream\n{form}\nendstream",
                form.len()
            ),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref_at = out.len();
        out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n").as_bytes(),
        );
        PdfDocument::from_bytes(out).unwrap()
    }

    fn doc_hidden_flags(doc: &PdfDocument, ops: &[ContentOp]) -> Vec<bool> {
        let page = crate::page::get_page(doc, 0).unwrap();
        let mut res = DocResources::page(doc, page.resources_ref.as_deref());
        let mut rec = Recorder::default();
        let options = InterpretOptions { enter_forms: true };
        interpret(ops, &mut res, Matrix::identity(), options, &mut rec);
        hidden_flags(&rec)
    }

    #[test]
    fn document_resources_resolve_properties_and_form_oc() {
        let draw = [op("Do", vec![name("Fm")])];
        assert_eq!(doc_hidden_flags(&oc_document("/OC 5 0 R"), &draw), [true]);
        assert_eq!(doc_hidden_flags(&oc_document(""), &draw), [false]);
        let in_section = [bdc_oc("L"), op("Do", vec![name("Fm")]), op("EMC", vec![])];
        assert_eq!(doc_hidden_flags(&oc_document(""), &in_section), [true]);
    }
}

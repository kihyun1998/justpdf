//! SVG output device — converts PDF content stream operations into SVG XML.

use std::collections::HashMap;
use std::fmt::Write as FmtWrite;
use std::sync::Arc;

use justpdf_core::PdfDocument;
use justpdf_core::color::{Color as PdfColor, ColorSpace};
use justpdf_core::content::{ContentOp, Operand, parse_content_stream};
use justpdf_core::font::{
    EncodingCMap, FontInfo, ToUnicodeCMap, descendant_font, parse_font_info, resolve_font_entries,
    type0_encoding_cmap,
};
use justpdf_core::object::{IndirectRef, PdfDict, PdfObject};
use justpdf_core::ocg::OCConfig;
use justpdf_core::page::{PageInfo, Rect};

use crate::error::{RenderError, Result};
use crate::graphics_state::{
    FontKey, GraphicsState, LineCap, LineJoin, MAX_NESTING_DEPTH, Matrix, PdfBlendMode,
};
use crate::image_pixels::{image_pixels, inline_image_dict};
use crate::optional_content;
use crate::resources::{ResourceScopes, Resources};
use crate::type3::{Type3Glyphs, sets_colour};

/// Resolved font for SVG rendering.
struct ResolvedFont {
    info: FontInfo,
    cmap: Option<Arc<ToUnicodeCMap>>,
    #[allow(dead_code)]
    font_data: Option<Vec<u8>>,
    /// A Type0 font's encoding CMap, codes to CIDs.
    cid_encoding: Option<EncodingCMap>,
    /// A Type3 font's glyphs.
    type3: Option<Arc<Type3Glyphs>>,
}

/// SVG rendering interpreter: walks content stream ops and builds SVG XML.
pub struct SvgRenderer<'a> {
    doc: &'a PdfDocument,
    state: GraphicsState,
    state_stack: Vec<GraphicsState>,
    /// The `state_stack` depth `Q` cannot pop below: that on entry to the
    /// content stream being executed.
    state_floor: usize,
    fonts: HashMap<FontKey, ResolvedFont>,
    /// The `/Resources` names resolve in.
    resources: ResourceScopes,
    /// Transform from PDF user space to SVG space.
    page_transform: Matrix,
    /// Current path being constructed (SVG path data string).
    path_data: Option<String>,
    pending_clip: Option<&'static str>,
    /// Collected SVG elements (body content).
    elements: Vec<String>,
    /// Collected SVG defs (clip paths, gradients, etc.).
    defs: Vec<String>,
    /// Counter for unique IDs (clip paths, etc.).
    id_counter: u32,
    /// Active clip path ID for the current graphics state.
    active_clip_id: Option<String>,
    /// Stack of clip path IDs.
    clip_id_stack: Vec<Option<String>>,
    /// How many Form XObjects and Type3 glyphs are being executed.
    nesting_depth: u32,
    /// Form XObjects and Type3 glyphs being executed, outermost first.
    running_streams: Vec<IndirectRef>,
    /// Whether the stream being executed describes a shape, as a Type3
    /// glyph's `d1` does: operators that set a colour are ignored.
    shape_only: bool,
    /// The document's default optional content configuration.
    oc_config: Option<OCConfig>,
    /// Marked-content nesting inside a hidden `/OC` section; while above 0,
    /// painting operators consume the path and draw nothing, text advances
    /// without being drawn, and XObjects, inline images and shadings are
    /// skipped.
    oc_skip_depth: u32,
    /// Page dimensions in points.
    page_width: f64,
    page_height: f64,
}

impl<'a> SvgRenderer<'a> {
    pub fn new(
        doc: &'a PdfDocument,
        page_transform: Matrix,
        page_width: f64,
        page_height: f64,
    ) -> Self {
        Self {
            doc,
            state: GraphicsState::default(),
            state_stack: Vec::new(),
            state_floor: 0,
            fonts: HashMap::new(),
            resources: ResourceScopes::default(),
            page_transform,
            path_data: None,
            pending_clip: None,
            elements: Vec::new(),
            defs: Vec::new(),
            id_counter: 0,
            active_clip_id: None,
            clip_id_stack: Vec::new(),
            nesting_depth: 0,
            running_streams: Vec::new(),
            shape_only: false,
            oc_config: optional_content::default_config(doc),
            oc_skip_depth: 0,
            page_width,
            page_height,
        }
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.id_counter += 1;
        format!("{}{}", prefix, self.id_counter)
    }

    /// Render a page's content streams and return the SVG XML string.
    pub fn render_page(mut self, page: &PageInfo) -> Result<String> {
        self.resources = ResourceScopes::for_page(self.doc, page);

        let content_data = self.get_page_content(page)?;
        if !content_data.is_empty() {
            let ops = parse_content_stream(&content_data).map_err(RenderError::Core)?;
            self.execute_ops(&ops)?;
        }

        Ok(self.build_svg())
    }

    fn build_svg(&self) -> String {
        let mut svg = String::new();
        let _ = write!(
            svg,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 {} {}" width="{}" height="{}">"#,
            self.page_width, self.page_height, self.page_width, self.page_height
        );

        // White background
        let _ = write!(
            svg,
            r#"
<rect width="{}" height="{}" fill="white"/>"#,
            self.page_width, self.page_height
        );

        if !self.defs.is_empty() {
            svg.push_str("\n<defs>");
            for d in &self.defs {
                svg.push('\n');
                svg.push_str(d);
            }
            svg.push_str("\n</defs>");
        }

        for el in &self.elements {
            svg.push('\n');
            svg.push_str(el);
        }

        svg.push_str("\n</svg>\n");
        svg
    }

    // -----------------------------------------------------------------------
    // Font resolution (mirrors RenderInterpreter)
    // -----------------------------------------------------------------------

    /// Selects the font named `name` in the current resource scope,
    /// resolving it on first use.
    fn select_font(&mut self, name: &[u8]) -> Option<FontKey> {
        let fonts = &self.fonts;
        let selection = self
            .resources
            .select_font(self.doc, name, |key| fonts.contains_key(key))?;
        if let Some(dict) = &selection.dict {
            let font = self.resolve_font(dict, &selection.key).ok()?;
            self.fonts.insert(selection.key.clone(), font);
        }
        Some(selection.key)
    }

    /// Selects the font object `font_ref`, as an ExtGState's `/Font` names
    /// it, resolving it on first use.
    fn select_font_ref(&mut self, font_ref: &IndirectRef) -> Option<FontKey> {
        let key = FontKey::Object(font_ref.clone());
        if !self.fonts.contains_key(&key) {
            let PdfObject::Dict(dict) = self.doc.resolve(font_ref).ok()? else {
                return None;
            };
            let font = self.resolve_font(&dict, &key).ok()?;
            self.fonts.insert(key.clone(), font);
        }
        Some(key)
    }

    fn resolve_font(&mut self, fd: &PdfDict, key: &FontKey) -> Result<ResolvedFont> {
        let doc = self.doc;
        let fd = &resolve_font_entries(fd, |r| doc.resolve(r).ok());
        let mut info = parse_font_info(fd);
        let type3 = (info.subtype == b"Type3").then(|| Arc::new(Type3Glyphs::new(doc, fd, key)));

        let cmap = if let Some(PdfObject::Reference(tu_ref)) = fd.get(b"ToUnicode") {
            let tu_ref = tu_ref.clone();
            if let Ok(PdfObject::Stream { dict, data }) = self.doc.resolve(&tu_ref) {
                let decoded = self.doc.decode_stream(&dict, &data).ok();
                decoded.map(|d| Arc::new(ToUnicodeCMap::parse(&d)))
            } else {
                None
            }
        } else {
            None
        };

        // Resolve CID font widths for Type0
        if info.subtype == b"Type0"
            && let Some(cid_dict) = descendant_font(fd, |r| doc.resolve(r).ok())
        {
            let cid_dict = resolve_font_entries(&cid_dict, |r| doc.resolve(r).ok());
            info.widths = parse_font_info(&cid_dict).widths;
        }
        let cid_encoding = (info.subtype == b"Type0").then(|| {
            type0_encoding_cmap(
                fd,
                |r| doc.resolve(r).ok(),
                |dict, data| doc.decode_stream(dict, data).ok(),
            )
        });

        Ok(ResolvedFont {
            info,
            cmap,
            font_data: None, // SVG uses <text>, not glyph outlines
            cid_encoding,
            type3,
        })
    }

    fn get_page_content(&mut self, page: &PageInfo) -> Result<Vec<u8>> {
        let contents = match &page.contents_ref {
            Some(c) => c.clone(),
            None => return Ok(Vec::new()),
        };

        match &contents {
            PdfObject::Reference(r) => {
                let r = r.clone();
                let obj = self.doc.resolve(&r)?;
                match obj {
                    PdfObject::Stream { dict, data } => {
                        Ok(self.doc.decode_stream(&dict, &data).unwrap_or_default())
                    }
                    PdfObject::Array(arr) => self.concat_content_streams(&arr),
                    _ => Ok(Vec::new()),
                }
            }
            PdfObject::Array(arr) => {
                let arr = arr.clone();
                self.concat_content_streams(&arr)
            }
            PdfObject::Stream { dict, data } => {
                Ok(self.doc.decode_stream(dict, data).unwrap_or_default())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn concat_content_streams(&mut self, arr: &[PdfObject]) -> Result<Vec<u8>> {
        let mut combined = Vec::new();
        for item in arr {
            let obj = match item {
                PdfObject::Reference(r) => {
                    let r = r.clone();
                    self.doc.resolve(&r)?
                }
                other => other.clone(),
            };
            if let PdfObject::Stream { dict, data } = obj
                && let Ok(decoded) = self.doc.decode_stream(&dict, &data)
            {
                combined.extend_from_slice(&decoded);
                combined.push(b' ');
            }
        }
        Ok(combined)
    }

    // -----------------------------------------------------------------------
    // Operator dispatch
    // -----------------------------------------------------------------------

    fn execute_ops(&mut self, ops: &[ContentOp]) -> Result<()> {
        for op in ops {
            if self.oc_skip_depth > 0 {
                match op.operator_str() {
                    "BMC" | "BDC" => self.oc_skip_depth += 1,
                    "EMC" => self.oc_skip_depth -= 1,
                    "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                        self.paint_path(None, false)
                    }
                    "Do" | "BI" | "sh" => {}
                    _ => self.execute_op(op)?,
                }
                continue;
            }
            self.execute_op(op)?;
        }
        Ok(())
    }

    fn execute_op(&mut self, op: &ContentOp) -> Result<()> {
        let operator = op.operator_str();
        let operands = &op.operands;

        if self.shape_only && sets_colour(operator) {
            return Ok(());
        }

        match operator {
            // --- Graphics state ---
            "q" => {
                self.state_stack.push(self.state.clone());
                self.clip_id_stack.push(self.active_clip_id.clone());
            }
            "Q" => {
                if self.state_stack.len() > self.state_floor {
                    if let Some(s) = self.state_stack.pop() {
                        self.state = s;
                    }
                    if let Some(clip_id) = self.clip_id_stack.pop() {
                        self.active_clip_id = clip_id;
                    }
                }
            }
            "cm" => {
                if operands.len() >= 6 {
                    let m = Matrix {
                        a: f(operands, 0),
                        b: f(operands, 1),
                        c: f(operands, 2),
                        d: f(operands, 3),
                        e: f(operands, 4),
                        f: f(operands, 5),
                    };
                    self.state.ctm = m.concat(&self.state.ctm);
                }
            }

            // Line parameters
            "w" => {
                if let Some(v) = operands.first().and_then(|o| o.as_f64()) {
                    self.state.line_width = v;
                }
            }
            "J" => {
                if let Some(v) = operands.first().and_then(|o| o.as_i64()) {
                    self.state.line_cap = match v {
                        1 => LineCap::Round,
                        2 => LineCap::Square,
                        _ => LineCap::Butt,
                    };
                }
            }
            "j" => {
                if let Some(v) = operands.first().and_then(|o| o.as_i64()) {
                    self.state.line_join = match v {
                        1 => LineJoin::Round,
                        2 => LineJoin::Bevel,
                        _ => LineJoin::Miter,
                    };
                }
            }
            "M" => {
                if let Some(v) = operands.first().and_then(|o| o.as_f64()) {
                    self.state.miter_limit = v;
                }
            }
            "d" => {
                if operands.len() >= 2 {
                    if let Some(arr) = operands[0].as_array() {
                        self.state.dash_pattern = arr.iter().filter_map(|o| o.as_f64()).collect();
                    }
                    self.state.dash_phase = f(operands, 1);
                }
            }

            // ExtGState
            "gs" => {
                if let Some(name) = operands.first().and_then(|o| o.as_name()) {
                    let _ = self.apply_extgstate(name);
                }
            }

            // --- Path construction ---
            "m" => {
                let pd = self.path_data.get_or_insert_with(String::new);
                let _ = write!(pd, "M{} {} ", fmt_f(f(operands, 0)), fmt_f(f(operands, 1)));
            }
            "l" => {
                if let Some(pd) = &mut self.path_data {
                    let _ = write!(pd, "L{} {} ", fmt_f(f(operands, 0)), fmt_f(f(operands, 1)));
                }
            }
            "c" => {
                if let Some(pd) = &mut self.path_data {
                    let _ = write!(
                        pd,
                        "C{} {} {} {} {} {} ",
                        fmt_f(f(operands, 0)),
                        fmt_f(f(operands, 1)),
                        fmt_f(f(operands, 2)),
                        fmt_f(f(operands, 3)),
                        fmt_f(f(operands, 4)),
                        fmt_f(f(operands, 5)),
                    );
                }
            }
            "v" => {
                if let Some(pd) = &mut self.path_data {
                    // 'v': first control point = current point (approximate with same coords)
                    let _ = write!(
                        pd,
                        "C{} {} {} {} {} {} ",
                        fmt_f(f(operands, 0)),
                        fmt_f(f(operands, 1)),
                        fmt_f(f(operands, 0)),
                        fmt_f(f(operands, 1)),
                        fmt_f(f(operands, 2)),
                        fmt_f(f(operands, 3)),
                    );
                }
            }
            "y" => {
                if let Some(pd) = &mut self.path_data {
                    // 'y': second control point = endpoint
                    let _ = write!(
                        pd,
                        "C{} {} {} {} {} {} ",
                        fmt_f(f(operands, 0)),
                        fmt_f(f(operands, 1)),
                        fmt_f(f(operands, 2)),
                        fmt_f(f(operands, 3)),
                        fmt_f(f(operands, 2)),
                        fmt_f(f(operands, 3)),
                    );
                }
            }
            "h" => self.close_path(),
            "re" => {
                if operands.len() >= 4 {
                    let x = f(operands, 0);
                    let y = f(operands, 1);
                    let w = f(operands, 2);
                    let h = f(operands, 3);
                    let pd = self.path_data.get_or_insert_with(String::new);
                    pd.push_str(&rect_path(x, y, x + w, y + h));
                }
            }

            // --- Path painting ---
            "S" => self.paint_path(None, true),
            "s" => {
                self.close_path();
                self.paint_path(None, true);
            }
            "f" | "F" => self.paint_path(Some("nonzero"), false),
            "f*" => self.paint_path(Some("evenodd"), false),
            "B" => self.paint_path(Some("nonzero"), true),
            "B*" => self.paint_path(Some("evenodd"), true),
            "b" => {
                self.close_path();
                self.paint_path(Some("nonzero"), true);
            }
            "b*" => {
                self.close_path();
                self.paint_path(Some("evenodd"), true);
            }
            "n" => self.paint_path(None, false),

            // --- Clipping ---
            "W" => self.pending_clip = Some("nonzero"),
            "W*" => self.pending_clip = Some("evenodd"),

            // --- Color operators ---
            "CS" => {
                if let Some(name) = operands.first().and_then(|o| o.as_name()) {
                    match self.colour_space(name) {
                        Some(cs) => {
                            self.state.stroke_color = cs.initial_color();
                            self.state.stroke_cs = cs;
                            self.state.stroke_pattern = None;
                        }
                        None => self.state.stroke_cs = ColorSpace::DeviceRGB,
                    }
                }
            }
            "cs" => {
                if let Some(name) = operands.first().and_then(|o| o.as_name()) {
                    match self.colour_space(name) {
                        Some(cs) => {
                            self.state.fill_color = cs.initial_color();
                            self.state.fill_cs = cs;
                            self.state.fill_pattern = None;
                        }
                        None => self.state.fill_cs = ColorSpace::DeviceRGB,
                    }
                }
            }
            "SC" | "SCN" => {
                let last_is_name = operands.last().and_then(|o| o.as_name());
                if last_is_name.is_some() {
                    self.state.stroke_pattern =
                        last_is_name.and_then(|n| self.resources.select_pattern(self.doc, n));
                    let comps: Vec<f64> = operands.iter().filter_map(|o| o.as_f64()).collect();
                    if !comps.is_empty() {
                        self.state.stroke_color = PdfColor { components: comps };
                    }
                } else {
                    let comps: Vec<f64> = operands.iter().filter_map(|o| o.as_f64()).collect();
                    if !comps.is_empty() {
                        self.state.stroke_color = PdfColor { components: comps };
                    }
                }
            }
            "sc" | "scn" => {
                let last_is_name = operands.last().and_then(|o| o.as_name());
                if last_is_name.is_some() {
                    self.state.fill_pattern =
                        last_is_name.and_then(|n| self.resources.select_pattern(self.doc, n));
                    let comps: Vec<f64> = operands.iter().filter_map(|o| o.as_f64()).collect();
                    if !comps.is_empty() {
                        self.state.fill_color = PdfColor { components: comps };
                    }
                } else {
                    let comps: Vec<f64> = operands.iter().filter_map(|o| o.as_f64()).collect();
                    if !comps.is_empty() {
                        self.state.fill_color = PdfColor { components: comps };
                    }
                }
            }
            "G" => {
                self.state.stroke_cs = ColorSpace::DeviceGray;
                self.state.stroke_color = PdfColor::gray(f(operands, 0));
            }
            "g" => {
                self.state.fill_cs = ColorSpace::DeviceGray;
                self.state.fill_color = PdfColor::gray(f(operands, 0));
            }
            "RG" => {
                self.state.stroke_cs = ColorSpace::DeviceRGB;
                self.state.stroke_color =
                    PdfColor::rgb(f(operands, 0), f(operands, 1), f(operands, 2));
            }
            "rg" => {
                self.state.fill_cs = ColorSpace::DeviceRGB;
                self.state.fill_color =
                    PdfColor::rgb(f(operands, 0), f(operands, 1), f(operands, 2));
            }
            "K" => {
                self.state.stroke_cs = ColorSpace::DeviceCMYK;
                self.state.stroke_color = PdfColor::cmyk(
                    f(operands, 0),
                    f(operands, 1),
                    f(operands, 2),
                    f(operands, 3),
                );
            }
            "k" => {
                self.state.fill_cs = ColorSpace::DeviceCMYK;
                self.state.fill_color = PdfColor::cmyk(
                    f(operands, 0),
                    f(operands, 1),
                    f(operands, 2),
                    f(operands, 3),
                );
            }

            // --- Text operators ---
            "BT" => {
                self.state.text_matrix = Matrix::identity();
                self.state.text_line_matrix = Matrix::identity();
            }
            "ET" => {}
            "Tc" => {
                self.state.text.char_spacing = f(operands, 0);
            }
            "Tw" => {
                self.state.text.word_spacing = f(operands, 0);
            }
            "Tz" => {
                self.state.text.horiz_scaling = f(operands, 0) / 100.0;
            }
            "TL" => {
                self.state.text.leading = f(operands, 0);
            }
            "Tf" => {
                if let Some(name) = operands.first().and_then(|o| o.as_name()) {
                    self.state.text.font = self.select_font(name);
                }
                if operands.len() > 1 {
                    self.state.text.font_size = f(operands, 1);
                }
            }
            "Tr" => {
                self.state.text.render_mode =
                    operands.first().and_then(|o| o.as_i64()).unwrap_or(0);
            }
            "Ts" => {
                self.state.text.text_rise = f(operands, 0);
            }
            "Td" => {
                let tx = f(operands, 0);
                let ty = f(operands, 1);
                let t = Matrix::translate(tx, ty);
                self.state.text_line_matrix = t.concat(&self.state.text_line_matrix);
                self.state.text_matrix = self.state.text_line_matrix;
            }
            "TD" => {
                let tx = f(operands, 0);
                let ty = f(operands, 1);
                self.state.text.leading = -ty;
                let t = Matrix::translate(tx, ty);
                self.state.text_line_matrix = t.concat(&self.state.text_line_matrix);
                self.state.text_matrix = self.state.text_line_matrix;
            }
            "Tm" => {
                if operands.len() >= 6 {
                    let m = Matrix {
                        a: f(operands, 0),
                        b: f(operands, 1),
                        c: f(operands, 2),
                        d: f(operands, 3),
                        e: f(operands, 4),
                        f: f(operands, 5),
                    };
                    self.state.text_matrix = m;
                    self.state.text_line_matrix = m;
                }
            }
            "T*" => {
                let leading = self.state.text.leading;
                let t = Matrix::translate(0.0, -leading);
                self.state.text_line_matrix = t.concat(&self.state.text_line_matrix);
                self.state.text_matrix = self.state.text_line_matrix;
            }
            "Tj" => {
                if let Some(s) = operands.first().and_then(|o| o.as_str()) {
                    self.render_text_string(s);
                }
            }
            "TJ" => {
                if let Some(arr) = operands.first().and_then(|o| o.as_array()) {
                    for item in arr {
                        match item {
                            Operand::String(s) => {
                                self.render_text_string(s);
                            }
                            Operand::Integer(n) => {
                                self.adjust_text_position(*n as f64);
                            }
                            Operand::Real(n) => {
                                self.adjust_text_position(*n);
                            }
                            _ => {}
                        }
                    }
                }
            }
            "'" => {
                let leading = self.state.text.leading;
                let t = Matrix::translate(0.0, -leading);
                self.state.text_line_matrix = t.concat(&self.state.text_line_matrix);
                self.state.text_matrix = self.state.text_line_matrix;
                if let Some(s) = operands.first().and_then(|o| o.as_str()) {
                    self.render_text_string(s);
                }
            }
            "\"" => {
                if operands.len() >= 3 {
                    self.state.text.word_spacing = f(operands, 0);
                    self.state.text.char_spacing = f(operands, 1);
                    let leading = self.state.text.leading;
                    let t = Matrix::translate(0.0, -leading);
                    self.state.text_line_matrix = t.concat(&self.state.text_line_matrix);
                    self.state.text_matrix = self.state.text_line_matrix;
                    if let Some(s) = operands.get(2).and_then(|o| o.as_str()) {
                        self.render_text_string(s);
                    }
                }
            }

            // --- XObject (images and forms) ---
            "Do" => {
                if let Some(name) = operands.first().and_then(|o| o.as_name()) {
                    let _ = self.do_xobject(name);
                }
            }

            // --- Inline image ---
            "BI" => {
                if let Some(Operand::InlineImage { dict, data }) = operands.first()
                    && !data.is_empty()
                {
                    let dict = inline_image_dict(dict, &self.resources, self.doc);
                    let _ = self.render_image(&dict, data);
                }
            }

            // --- Marked content: a hidden /OC section draws nothing through its matching EMC ---
            "BDC" => {
                if let Some(config) = &self.oc_config
                    && !optional_content::section_visible(
                        operands,
                        &self.resources,
                        self.doc,
                        config,
                    )
                {
                    self.oc_skip_depth = 1;
                }
            }
            "BMC" | "EMC" | "MP" | "DP" => {}

            // --- Shading (skip for now) ---
            "sh" => {}

            // --- Type3 font ---
            "d0" | "d1" => {}

            // --- Compatibility ---
            "BX" | "EX" => {}

            _ => {}
        }

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Path rendering helpers
    // -----------------------------------------------------------------------

    fn effective_transform(&self) -> Matrix {
        self.state.ctm.concat(&self.page_transform)
    }

    fn svg_transform_attr(&self) -> String {
        transform_attr(&self.effective_transform())
    }

    fn fill_rgb(&self) -> [u8; 3] {
        let rgb = self.state.fill_color.to_rgb(&self.state.fill_cs);
        rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    fn fill_color_svg(&self) -> String {
        let [r, g, b] = self.fill_rgb();
        format!("rgb({r},{g},{b})")
    }

    fn stroke_color_svg(&self) -> String {
        let rgb = self.state.stroke_color.to_rgb(&self.state.stroke_cs);
        format!(
            "rgb({},{},{})",
            (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    }

    fn opacity_attrs(&self, for_fill: bool, for_stroke: bool) -> String {
        let mut attrs = String::new();
        if for_fill && self.state.fill_alpha < 1.0 {
            let _ = write!(attrs, " fill-opacity=\"{}\"", fmt_f(self.state.fill_alpha));
        }
        if for_stroke && self.state.stroke_alpha < 1.0 {
            let _ = write!(
                attrs,
                " stroke-opacity=\"{}\"",
                fmt_f(self.state.stroke_alpha)
            );
        }
        attrs
    }

    fn blend_mode_attr(&self) -> String {
        let bm = match self.state.blend_mode {
            PdfBlendMode::Normal => return String::new(),
            PdfBlendMode::Multiply => "multiply",
            PdfBlendMode::Screen => "screen",
            PdfBlendMode::Overlay => "overlay",
            PdfBlendMode::Darken => "darken",
            PdfBlendMode::Lighten => "lighten",
            PdfBlendMode::ColorDodge => "color-dodge",
            PdfBlendMode::ColorBurn => "color-burn",
            PdfBlendMode::HardLight => "hard-light",
            PdfBlendMode::SoftLight => "soft-light",
            PdfBlendMode::Difference => "difference",
            PdfBlendMode::Exclusion => "exclusion",
            PdfBlendMode::Hue => "hue",
            PdfBlendMode::Saturation => "saturation",
            PdfBlendMode::Color => "color",
            PdfBlendMode::Luminosity => "luminosity",
        };
        format!(" style=\"mix-blend-mode:{}\"", bm)
    }

    /// `element` under the clip and the blend mode in force. They go on a `<g>`
    /// around it, since a `<clipPath>` is placed in the user space of the
    /// element referring to it, that element's `transform` included (SVG 1.1
    /// §14.3.5), and nothing inside a `clip-path` blends with what is outside
    /// (CSS Masking 1, `clip-path`: a stacking context).
    fn clipped(&self, element: String) -> String {
        let clip = self.clip_attr();
        let bm = self.blend_mode_attr();
        if clip.is_empty() && bm.is_empty() {
            return element;
        }
        format!("<g{clip}{bm}>{element}</g>")
    }

    fn clip_attr(&self) -> String {
        match &self.active_clip_id {
            Some(id) => format!(" clip-path=\"url(#{})\"", id),
            None => String::new(),
        }
    }

    fn stroke_attrs(&self) -> String {
        let mut attrs = String::new();
        let _ = write!(attrs, " stroke-width=\"{}\"", fmt_f(self.state.line_width));
        match self.state.line_cap {
            LineCap::Butt => {}
            LineCap::Round => attrs.push_str(" stroke-linecap=\"round\""),
            LineCap::Square => attrs.push_str(" stroke-linecap=\"square\""),
        }
        match self.state.line_join {
            LineJoin::Miter => {}
            LineJoin::Round => attrs.push_str(" stroke-linejoin=\"round\""),
            LineJoin::Bevel => attrs.push_str(" stroke-linejoin=\"bevel\""),
        }
        if self.state.miter_limit != 4.0 {
            let _ = write!(
                attrs,
                " stroke-miterlimit=\"{}\"",
                fmt_f(self.state.miter_limit)
            );
        }
        if !self.state.dash_pattern.is_empty() {
            let dashes: Vec<String> = self.state.dash_pattern.iter().map(|d| fmt_f(*d)).collect();
            let _ = write!(attrs, " stroke-dasharray=\"{}\"", dashes.join(","));
            if self.state.dash_phase != 0.0 {
                let _ = write!(
                    attrs,
                    " stroke-dashoffset=\"{}\"",
                    fmt_f(self.state.dash_phase)
                );
            }
        }
        attrs
    }

    fn close_path(&mut self) {
        if let Some(pd) = &mut self.path_data {
            pd.push_str("Z ");
        }
    }

    fn paint_path(&mut self, fill_rule: Option<&str>, stroke: bool) {
        let clip = self.pending_clip.take();
        let Some(pd) = self.path_data.take() else {
            return;
        };
        match (fill_rule, stroke) {
            (Some(rule), true) => self.fill_and_stroke_path(&pd, rule),
            (Some(rule), false) => self.fill_path(&pd, rule),
            (None, true) => self.stroke_path(&pd),
            (None, false) => {}
        }
        if let Some(rule) = clip {
            self.apply_clip(&pd, rule, &self.svg_transform_attr());
        }
    }

    fn fill_path(&mut self, pd: &str, fill_rule: &str) {
        let transform = self.svg_transform_attr();
        let fill = self.fill_color_svg();
        let opacity = self.opacity_attrs(true, false);
        let rule = if fill_rule == "evenodd" {
            " fill-rule=\"evenodd\""
        } else {
            ""
        };
        self.elements.push(self.clipped(format!(
            "<path d=\"{}\" fill=\"{}\"{} stroke=\"none\"{}{}/>",
            pd.trim(),
            fill,
            rule,
            transform,
            opacity,
        )));
    }

    fn stroke_path(&mut self, pd: &str) {
        let transform = self.svg_transform_attr();
        let stroke = self.stroke_color_svg();
        let opacity = self.opacity_attrs(false, true);
        let stroke_attrs = self.stroke_attrs();
        self.elements.push(self.clipped(format!(
            "<path d=\"{}\" fill=\"none\" stroke=\"{}\"{}{}{}/>",
            pd.trim(),
            stroke,
            stroke_attrs,
            transform,
            opacity,
        )));
    }

    fn fill_and_stroke_path(&mut self, pd: &str, fill_rule: &str) {
        let transform = self.svg_transform_attr();
        let fill = self.fill_color_svg();
        let stroke = self.stroke_color_svg();
        let opacity = self.opacity_attrs(true, true);
        let stroke_attrs = self.stroke_attrs();
        let rule = if fill_rule == "evenodd" {
            " fill-rule=\"evenodd\""
        } else {
            ""
        };
        self.elements.push(self.clipped(format!(
            "<path d=\"{}\" fill=\"{}\"{} stroke=\"{}\"{}{}{}/>",
            pd.trim(),
            fill,
            rule,
            stroke,
            stroke_attrs,
            transform,
            opacity,
        )));
    }

    fn apply_clip(&mut self, pd: &str, clip_rule: &str, transform: &str) {
        let clip_id = self.next_id("clip");
        let rule = if clip_rule == "evenodd" {
            " clip-rule=\"evenodd\""
        } else {
            ""
        };
        let outer = self.clip_attr();
        self.defs.push(format!(
            "<clipPath id=\"{}\"{}><path d=\"{}\"{}{}/></clipPath>",
            clip_id,
            outer,
            pd.trim(),
            rule,
            transform,
        ));
        self.active_clip_id = Some(clip_id);
    }

    // -----------------------------------------------------------------------
    // Text rendering
    // -----------------------------------------------------------------------

    fn render_text_string(&mut self, string_bytes: &[u8]) {
        let font = match self
            .state
            .text
            .font
            .as_ref()
            .and_then(|k| self.fonts.get(k))
        {
            Some(f) => f,
            None => return,
        };

        let font_size = self.state.text.font_size;
        let horiz_scaling = self.state.text.horiz_scaling;
        let char_spacing = self.state.text.char_spacing;
        let word_spacing = self.state.text.word_spacing;
        let text_rise = self.state.text.text_rise;
        let cmap = font.cmap.clone();
        let type3 = font.type3.clone();
        let invisible = self.state.text.is_invisible(type3.is_some());
        // Decode char codes and their CIDs
        let (char_codes, cids): (Vec<u32>, Vec<u32>) = match &font.cid_encoding {
            Some(cmap) => cmap
                .decode(string_bytes)
                .into_iter()
                .map(|c| (c.code, c.cid))
                .unzip(),
            None => string_bytes.iter().map(|&b| (b as u32, b as u32)).unzip(),
        };

        // Get widths
        let widths: Vec<f64> = cids
            .iter()
            .map(|cid| font.info.widths.get_width(*cid))
            .collect();

        // Get font family name from font info
        let font_family = extract_font_family(&font.info);

        for (i, code) in char_codes.iter().enumerate() {
            let width = widths[i];
            let w0 = width / 1000.0;

            if !invisible && self.oc_skip_depth == 0 {
                if let Some(type3) = &type3 {
                    self.render_type3_glyph(type3, *code as u8);
                } else if let Some(text) = match &cmap {
                    Some(cmap) => cmap.lookup(*code),
                    // Basic ASCII fallback
                    None if *code < 128 => char::from_u32(*code).map(|c| c.to_string()),
                    None => None,
                } {
                    // Emit a <text> element
                    let trm = self
                        .state
                        .text
                        .to_text_space()
                        .concat(&self.state.text_matrix)
                        .concat(&self.state.ctm)
                        .concat(&self.page_transform);

                    if let Some((place, size)) = text_place(&trm) {
                        let fill_color = self.fill_color_svg();
                        let opacity = self.opacity_attrs(true, false);
                        let escaped = xml_escape(&text);
                        self.elements.push(self.clipped(format!(
                            "<text{place} font-family=\"{}\" font-size=\"{size}\" fill=\"{}\"{}>{}</text>",
                            xml_escape(&font_family), fill_color, opacity, escaped,
                        )));
                    }
                } else {
                    // Fallback: draw a rectangle placeholder
                    let glyph_width = w0 * font_size * horiz_scaling;
                    if glyph_width.abs() > 0.001 {
                        let trm = self
                            .state
                            .text_matrix
                            .concat(&self.state.ctm)
                            .concat(&self.page_transform);

                        let fill_color = self.fill_color_svg();
                        let opacity = self.opacity_attrs(true, false);

                        let rx = 0.0_f64;
                        let ry = text_rise - font_size * 0.2;
                        let rw = glyph_width;
                        let rh = font_size * 0.8;

                        let pd = rect_path(rx, ry, rx + rw, ry + rh);

                        self.elements.push(self.clipped(format!(
                            "<path d=\"{}\" fill=\"{}\" stroke=\"none\"{}{}/>",
                            pd.trim(),
                            fill_color,
                            transform_attr(&trm),
                            opacity,
                        )));
                    }
                }
            }

            // Advance text matrix
            let tx = (w0 * font_size + char_spacing) * horiz_scaling;
            let tx = if *code == 32 {
                tx + word_spacing * horiz_scaling
            } else {
                tx
            };

            let advance = Matrix::translate(tx, 0.0);
            self.state.text_matrix = advance.concat(&self.state.text_matrix);
        }
    }

    /// Runs the CharProc of `code` at the current text position. Nothing is
    /// drawn for a code without one, for a glyph that is already being drawn,
    /// or past the depth limit Form XObjects have.
    fn render_type3_glyph(&mut self, type3: &Type3Glyphs, code: u8) {
        let Some(glyph) = type3.glyph(self.doc, code) else {
            return;
        };
        self.with_form_or_glyph(&glyph.stream, type3.resources.clone(), |this| {
            this.nested_stream(|this| {
                type3.start(glyph, &mut this.state);
                this.shape_only |= glyph.shape_only;
                let _ = this.execute_ops(&glyph.ops);
            });
        });
    }

    fn adjust_text_position(&mut self, amount: f64) {
        let font_size = self.state.text.font_size;
        let horiz_scaling = self.state.text.horiz_scaling;
        let tx = -amount / 1000.0 * font_size * horiz_scaling;
        let advance = Matrix::translate(tx, 0.0);
        self.state.text_matrix = advance.concat(&self.state.text_matrix);
    }

    // -----------------------------------------------------------------------
    // XObject handling
    // -----------------------------------------------------------------------

    fn do_xobject(&mut self, name: &[u8]) -> Result<()> {
        let xobj = self.resolve_xobject(name)?;
        let xobj = match xobj {
            Some(x) => x,
            None => return Ok(()),
        };
        let dict = match &xobj {
            XObjectData::Image { dict, .. } | XObjectData::Form { dict, .. } => dict,
        };
        if !optional_content::entry_visible(dict, self.doc, self.oc_config.as_ref()) {
            return Ok(());
        }

        match xobj {
            XObjectData::Image { dict, data } => {
                let _ = self.render_image(&dict, &data);
            }
            XObjectData::Form {
                obj_ref,
                dict,
                data,
            } => {
                let resources = Resources::of_stream(self.doc, &dict, Some(&obj_ref));
                self.with_form_or_glyph(&obj_ref, resources, |this| {
                    let _ = this.render_form_xobject(&dict, &data);
                });
            }
        }

        Ok(())
    }

    /// Runs `f` with the Form XObject or Type3 glyph `stream` recorded as being
    /// executed, inside the scope of its `resources`. Does nothing when `stream`
    /// is being executed already or is nested past `MAX_NESTING_DEPTH`.
    fn with_form_or_glyph(
        &mut self,
        stream: &IndirectRef,
        resources: Option<Resources>,
        f: impl FnOnce(&mut Self),
    ) {
        if self.nesting_depth > MAX_NESTING_DEPTH || self.running_streams.contains(stream) {
            return;
        }
        self.nesting_depth += 1;
        self.running_streams.push(stream.clone());
        let entered = resources.is_some();
        if let Some(resources) = resources {
            self.resources.enter(resources);
        }
        f(self);
        if entered {
            self.resources.leave();
        }
        self.running_streams.pop();
        self.nesting_depth -= 1;
    }

    fn resolve_xobject(&mut self, name: &[u8]) -> Result<Option<XObjectData>> {
        let Some(found) = self.resources.lookup(self.doc, b"XObject", name)? else {
            return Ok(None);
        };
        let Some(xobj_ref) = found.obj_ref else {
            return Ok(None);
        };
        let xobj = found.object;

        match xobj {
            PdfObject::Stream { dict, data } => {
                let subtype = dict.get_name(b"Subtype").unwrap_or(b"");
                match subtype {
                    b"Image" => Ok(Some(XObjectData::Image { dict, data })),
                    b"Form" => match self.doc.decode_stream(&dict, &data) {
                        Ok(decoded) => Ok(Some(XObjectData::Form {
                            obj_ref: xobj_ref,
                            dict,
                            data: decoded,
                        })),
                        Err(_) => Ok(None),
                    },
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    fn render_image(&mut self, dict: &PdfDict, data: &[u8]) -> Result<()> {
        let image = image_pixels(dict, data, self.fill_rgb(), self.doc)?;
        let (w, h) = (image.width, image.height);

        // Encode as PNG, then base64
        let png_bytes = encode_rgba_to_png(&image.rgba, w, h);
        let b64 = base64_encode(&png_bytes);

        let full_transform = image
            .to_unit_square()
            .concat(&self.state.ctm)
            .concat(&self.page_transform);

        let opacity = if self.state.fill_alpha < 1.0 {
            format!(" opacity=\"{}\"", fmt_f(self.state.fill_alpha))
        } else {
            String::new()
        };

        self.elements.push(self.clipped(format!(
            "<image width=\"{}\" height=\"{}\" href=\"data:image/png;base64,{}\"{} preserveAspectRatio=\"none\"{}/>",
            w, h, b64,
            transform_attr(&full_transform),
            opacity,
        )));

        Ok(())
    }

    /// The colour space `cs`/`CS` name: a device space by name, else the
    /// `/ColorSpace` resource of that name in the current scope, resolved
    /// (DeviceRGB when there is none). `None` for `/Pattern`.
    fn colour_space(&self, name: &[u8]) -> Option<ColorSpace> {
        match name {
            b"DeviceGray" | b"G" => return Some(ColorSpace::DeviceGray),
            b"DeviceRGB" | b"RGB" => return Some(ColorSpace::DeviceRGB),
            b"DeviceCMYK" | b"CMYK" => return Some(ColorSpace::DeviceCMYK),
            b"Pattern" => return None,
            _ => {}
        }
        match self.resources.lookup(self.doc, b"ColorSpace", name) {
            Ok(Some(found)) => Some(ColorSpace::resolve(&found.object, self.doc)),
            _ => Some(ColorSpace::DeviceRGB),
        }
    }

    fn render_form_xobject(&mut self, dict: &PdfDict, data: &[u8]) -> Result<()> {
        let ops = parse_content_stream(data).map_err(RenderError::Core)?;
        self.nested_stream(|this| {
            if let Some(matrix_arr) = dict.get_array(b"Matrix")
                && matrix_arr.len() >= 6
            {
                let m = Matrix {
                    a: matrix_arr[0].as_f64().unwrap_or(1.0),
                    b: matrix_arr[1].as_f64().unwrap_or(0.0),
                    c: matrix_arr[2].as_f64().unwrap_or(0.0),
                    d: matrix_arr[3].as_f64().unwrap_or(1.0),
                    e: matrix_arr[4].as_f64().unwrap_or(0.0),
                    f: matrix_arr[5].as_f64().unwrap_or(0.0),
                };
                this.state.ctm = m.concat(&this.state.ctm);
            }
            if let Some(bbox) = dict.get_array(b"BBox").and_then(Rect::from_pdf_array) {
                let to_page = this.effective_transform();
                let corners = rect_corners(bbox.llx, bbox.lly, bbox.urx, bbox.ury)
                    .map(|(x, y)| to_page.transform_point(x, y));
                this.apply_clip(&quad_path(corners), "nonzero", "");
            }
            let _ = this.execute_ops(&ops);
        });
        Ok(())
    }

    /// Runs `f` as a nested content stream: on a copy of the graphics state
    /// with no path, pending clip or hidden section open, where `Q` cannot pop
    /// below the state on entry. Afterwards the stacks are unwound to their
    /// depth on entry and the caller's state, path, pending clip and
    /// `shape_only` are restored.
    fn nested_stream(&mut self, f: impl FnOnce(&mut Self)) {
        let depth = self.state_stack.len();
        self.state_stack.push(self.state.clone());
        self.clip_id_stack.push(self.active_clip_id.clone());
        let floor = std::mem::replace(&mut self.state_floor, depth + 1);
        let path = self.path_data.take();
        let pending_clip = self.pending_clip.take();
        let oc_skip = std::mem::replace(&mut self.oc_skip_depth, 0);
        let shape_only = self.shape_only;

        f(self);

        self.shape_only = shape_only;
        self.state_stack.truncate(depth + 1);
        self.clip_id_stack.truncate(depth + 1);
        if let Some(s) = self.state_stack.pop() {
            self.state = s;
        }
        if let Some(clip_id) = self.clip_id_stack.pop() {
            self.active_clip_id = clip_id;
        }
        self.state_floor = floor;
        self.path_data = path;
        self.pending_clip = pending_clip;
        self.oc_skip_depth = oc_skip;
    }

    // -----------------------------------------------------------------------
    // ExtGState
    // -----------------------------------------------------------------------

    fn apply_extgstate(&mut self, name: &[u8]) -> Result<()> {
        let gs_obj = match self.resources.lookup(self.doc, b"ExtGState", name)? {
            Some(found) => found.object,
            None => return Ok(()),
        };

        if let PdfObject::Dict(gs_dict) = &gs_obj {
            if let Some(PdfObject::Array(font)) = gs_dict.get(b"Font")
                && let [PdfObject::Reference(font_ref), size] = font.as_slice()
                && let Some(size) = size.as_f64()
                && let Some(key) = self.select_font_ref(font_ref)
            {
                self.state.text.font = Some(key);
                self.state.text.font_size = size;
            }
            if let Some(lw) = gs_dict.get(b"LW").and_then(|o| o.as_f64()) {
                self.state.line_width = lw;
            }
            if let Some(lc) = gs_dict.get(b"LC").and_then(|o| o.as_i64()) {
                self.state.line_cap = match lc {
                    1 => LineCap::Round,
                    2 => LineCap::Square,
                    _ => LineCap::Butt,
                };
            }
            if let Some(lj) = gs_dict.get(b"LJ").and_then(|o| o.as_i64()) {
                self.state.line_join = match lj {
                    1 => LineJoin::Round,
                    2 => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                };
            }
            if let Some(ml) = gs_dict.get(b"ML").and_then(|o| o.as_f64()) {
                self.state.miter_limit = ml;
            }
            if let Some(a) = gs_dict.get(b"ca").and_then(|o| o.as_f64()) {
                self.state.fill_alpha = a;
            }
            if let Some(a) = gs_dict.get(b"CA").and_then(|o| o.as_f64()) {
                self.state.stroke_alpha = a;
            }
            if let Some(bm_name) = gs_dict.get(b"BM").and_then(|o| o.as_name()) {
                self.state.blend_mode = PdfBlendMode::from_name(bm_name);
            }
        }

        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helper types and functions
// ---------------------------------------------------------------------------

enum XObjectData {
    Image {
        dict: PdfDict,
        data: Vec<u8>,
    },
    Form {
        obj_ref: IndirectRef,
        dict: PdfDict,
        data: Vec<u8>,
    },
}

/// Extract operand as f64 at the given index.
fn f(operands: &[Operand], idx: usize) -> f64 {
    operands.get(idx).and_then(|o| o.as_f64()).unwrap_or(0.0)
}

fn rect_path(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    quad_path(rect_corners(x0, y0, x1, y1))
}

fn rect_corners(x0: f64, y0: f64, x1: f64, y1: f64) -> [(f64, f64); 4] {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

fn quad_path(corners: [(f64, f64); 4]) -> String {
    let [a, b, c, d] = corners.map(|(x, y)| format!("{} {}", fmt_f(x), fmt_f(y)));
    format!("M{a} L{b} L{c} L{d} Z ")
}

/// Format a float compactly (avoid trailing zeros).
fn fmt_f(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round() as i64)
    } else {
        fmt_decimals(v, 4)
    }
}

fn fmt_decimals(v: f64, decimals: usize) -> String {
    let fixed = format!("{v:.decimals$}");
    match fixed.trim_end_matches('0').trim_end_matches('.') {
        "-0" => "0".to_string(),
        short => short.to_string(),
    }
}

fn transform_attr(m: &Matrix) -> String {
    let [a, b] = fmt_unit_vector([m.a, m.b]);
    let [c, d] = fmt_unit_vector([m.c, m.d]);
    let [e, f] = [m.e, m.f].map(fmt_f);
    format!(" transform=\"matrix({a},{b},{c},{d},{e},{f})\"")
}

fn text_place(trm: &Matrix) -> Option<(String, String)> {
    let size = trm.font_size_scale();
    let written_size = (size * 1e4).round() / 1e4;
    if ![trm.e, trm.f, written_size].iter().all(|v| v.is_finite()) {
        return None;
    }
    let is_upright = [trm.a - size, trm.b, trm.d + size]
        .iter()
        .all(|v| v.abs() <= size * 1e-9);
    if is_upright {
        let place = format!(" x=\"{}\" y=\"{}\"", fmt_f(trm.e), fmt_f(trm.f));
        return Some((place, fmt_f(size)));
    }
    let to_page = Matrix {
        a: trm.a / written_size,
        b: trm.b / written_size,
        c: -trm.c / written_size,
        d: -trm.d / written_size,
        e: trm.e,
        f: trm.f,
    };
    [to_page.a, to_page.b, to_page.c, to_page.d]
        .iter()
        .all(|v| v.is_finite())
        .then(|| (transform_attr(&to_page), fmt_f(written_size)))
}

fn fmt_unit_vector([x, y]: [f64; 2]) -> [String; 2] {
    let decimals = 8.0 - x.abs().max(y.abs()).log10().floor();
    if decimals.is_finite() && decimals > 4.0 {
        [x, y].map(|v| fmt_decimals(v, decimals as usize))
    } else {
        [x, y].map(fmt_f)
    }
}

/// Escape special XML characters.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Extract a reasonable font-family name from FontInfo.
fn extract_font_family(info: &FontInfo) -> String {
    let base = String::from_utf8_lossy(&info.base_font).to_string();
    if base.is_empty() {
        return "sans-serif".to_string();
    }
    // Strip the subset prefix (6 chars + '+') if present, e.g. "ABCDEF+Arial" -> "Arial"
    let name = if base.len() > 7 && base.as_bytes()[6] == b'+' {
        &base[7..]
    } else {
        &base
    };
    // Replace common separators
    name.replace([',', '-'], " ")
}

/// Encode RGBA data as PNG bytes (minimal encoder without external crate).
fn encode_rgba_to_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    // Use the image crate which is already a dependency
    let mut buf = std::io::Cursor::new(Vec::new());
    let encoder = ::image::codecs::png::PngEncoder::new(&mut buf);
    let _ = ::image::ImageEncoder::write_image(
        encoder,
        rgba,
        width,
        height,
        ::image::ColorType::Rgba8.into(),
    );
    buf.into_inner()
}

/// Simple base64 encoder (no external dependency).
fn base64_encode(data: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(data.len().div_ceil(3) * 4);

    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };

        let n = (b0 << 16) | (b1 << 8) | b2;

        result.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
        result.push(CHARS[((n >> 12) & 0x3F) as usize] as char);

        if chunk.len() > 1 {
            result.push(CHARS[((n >> 6) & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }

        if chunk.len() > 2 {
            result.push(CHARS[(n & 0x3F) as usize] as char);
        } else {
            result.push('=');
        }
    }

    result
}

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use crate::annot::placement::{PlacedForms, isolated_streams, shown_appearance};
use crate::content::{isolated, parse_content_stream, write_content};
use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::contents::read_page_content;
use crate::page::{collect_pages_with_inherited, is_page_tree_node};
use crate::parser::PdfDocument;
use crate::writer::PdfWriter;
use crate::writer::encode::make_stream;
use crate::writer::image;
use crate::writer::modify::SignedRewrite;
use crate::writer::page::PageBuilder;
use crate::writer::serialize::serialize_pdf;

/// Builds one new PDF from the pages of documents and from images, in the order
/// they are added.
///
/// A merged page keeps its `/Contents`, `/Resources`, page boxes, `/Rotate`,
/// `/UserUnit` and annotations, with the values it inherited written into it.
/// A link that names a page of its document directly leads to the merged page;
/// a reference to a page that is not merged, or to the document's catalog,
/// becomes null. The merged catalog has no outlines, page labels, named
/// destinations, form dictionary, structure tree or layer settings, so a link
/// to a named destination leads nowhere and what a layer that is off hides is
/// shown. No signature covers the output, so what a signature looks like is
/// drawn on its page, and its widget and value are left out. The output is
/// never encrypted.
///
/// An error that one input caused is a [`JustPdfError::MergeInput`] with the
/// input's position among everything added, counted from 0. An input that could
/// not be added is not counted, and the merger stays usable.
pub struct DocumentMerger {
    writer: PdfWriter,
    pages_num: u32,
    catalog_num: u32,
    pages: Vec<IndirectRef>,
    input_count: usize,
    signed_rewrites: Vec<(usize, SignedRewrite)>,
}

impl DocumentMerger {
    pub fn new() -> Self {
        let mut writer = PdfWriter::new();
        let pages_num = writer.alloc_object_num();
        let catalog_num = writer.alloc_object_num();
        Self {
            writer,
            pages_num,
            catalog_num,
            pages: Vec::new(),
            input_count: 0,
            signed_rewrites: Vec::new(),
        }
    }

    /// Add every page of `doc`. An encrypted document must be authenticated
    /// first (`JustPdfError::EncryptedDocument` otherwise).
    pub fn add_document(&mut self, doc: &PdfDocument) -> Result<()> {
        let index = self.add(|writer, pages_ref| graft_pages(writer, doc, pages_ref))?;
        self.signed_rewrites.push((index, SignedRewrite::of(doc)));
        Ok(())
    }

    /// Add a JPEG or a PNG as a page of its own, embedded as
    /// [`embed_jpeg`](crate::writer::embed_jpeg) and
    /// [`embed_png`](crate::writer::embed_png) do. The page has the proportions
    /// the image is seen in, at the largest size an A4 sheet holds, landscape
    /// for a landscape image, and no margins. `JustPdfError::InvalidImage` for
    /// any other data.
    pub fn add_image(&mut self, data: &[u8]) -> Result<()> {
        self.add(|writer, pages_ref| {
            let embedded = image::embed(writer, data)?;
            let (width, height) = photo_page_size(embedded.width, embedded.height);
            let name = embedded.resource_name();
            let mut page = PageBuilder::new(width, height);
            page.add_image(&name, embedded.xobject);
            page.draw_image(&name, 0.0, 0.0, width, height);
            Ok(vec![page.build(writer, pages_ref)])
        })?;
        Ok(())
    }

    /// Write the merged PDF. Without `allow_invalidating_signatures`, the first
    /// document whose `/AcroForm /SigFlags` has AppendOnly set is refused with
    /// `JustPdfError::SignedDocument`. `JustPdfError::EmptyMerge` when no page
    /// was added. The merger stays as it was, so a refused merge can be built
    /// again with the opt-in.
    pub fn build(&mut self, allow_invalidating_signatures: bool) -> Result<Vec<u8>> {
        for (index, rewrite) in &self.signed_rewrites {
            rewrite
                .check(allow_invalidating_signatures)
                .map_err(|error| caused_by(*index, error))?;
        }
        if self.pages.is_empty() {
            return Err(JustPdfError::EmptyMerge);
        }
        let kids = self.pages.iter().cloned().map(PdfObject::Reference);
        let mut pages = PdfDict::new();
        pages.insert(b"Type".to_vec(), PdfObject::Name(b"Pages".to_vec()));
        pages.insert(b"Kids".to_vec(), PdfObject::Array(kids.collect()));
        pages.insert(
            b"Count".to_vec(),
            PdfObject::Integer(self.pages.len() as i64),
        );
        self.writer
            .set_object(self.pages_num, PdfObject::Dict(pages));

        let mut catalog = PdfDict::new();
        catalog.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
        catalog.insert(
            b"Pages".to_vec(),
            PdfObject::Reference(new_ref(self.pages_num)),
        );
        self.writer
            .set_object(self.catalog_num, PdfObject::Dict(catalog));

        let catalog_ref = new_ref(self.catalog_num);
        serialize_pdf(&self.writer.objects, (1, 7), &catalog_ref, None)
    }

    fn add(
        &mut self,
        write_pages: impl FnOnce(&mut PdfWriter, &IndirectRef) -> Result<Vec<IndirectRef>>,
    ) -> Result<usize> {
        let object_count = self.writer.objects.len();
        let next_obj_num = self.writer.next_obj_num;
        match write_pages(&mut self.writer, &new_ref(self.pages_num)) {
            Ok(pages) => {
                self.pages.extend(pages);
                let index = self.input_count;
                self.input_count += 1;
                Ok(index)
            }
            Err(error) => {
                self.writer.objects.truncate(object_count);
                self.writer.next_obj_num = next_obj_num;
                Err(caused_by(self.input_count, error))
            }
        }
    }
}

impl Default for DocumentMerger {
    fn default() -> Self {
        Self::new()
    }
}

/// Merge the pages of `docs`, all pages of the first, then all of the second,
/// and so on, as [`DocumentMerger`] does.
pub fn merge_documents(
    docs: &[&PdfDocument],
    allow_invalidating_signatures: bool,
) -> Result<Vec<u8>> {
    let mut merger = DocumentMerger::new();
    for doc in docs {
        merger.add_document(doc)?;
    }
    merger.build(allow_invalidating_signatures)
}

fn photo_page_size(width: u32, height: u32) -> (f64, f64) {
    const A4_SHORT_MM: f64 = 210.0;
    const A4_LONG_MM: f64 = 297.0;
    const POINTS_PER_MM: f64 = 72.0 / 25.4;
    let (sheet_width, sheet_height) = if width > height {
        (A4_LONG_MM, A4_SHORT_MM)
    } else {
        (A4_SHORT_MM, A4_LONG_MM)
    };
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (sheet_width / width).min(sheet_height / height) * POINTS_PER_MM;
    (width * scale, height * scale)
}

fn caused_by(index: usize, error: JustPdfError) -> JustPdfError {
    JustPdfError::MergeInput {
        index,
        source: Box::new(error),
    }
}

fn new_ref(obj_num: u32) -> IndirectRef {
    IndirectRef {
        obj_num,
        gen_num: 0,
    }
}

const PAGE_KEYS: [&[u8]; 10] = [
    b"Contents",
    b"Resources",
    b"MediaBox",
    b"CropBox",
    b"BleedBox",
    b"TrimBox",
    b"ArtBox",
    b"Rotate",
    b"UserUnit",
    b"Annots",
];

fn graft_pages(
    writer: &mut PdfWriter,
    doc: &PdfDocument,
    new_pages_ref: &IndirectRef,
) -> Result<Vec<IndirectRef>> {
    let pages = collect_pages_with_inherited(doc)?;
    let mut grafted = Grafted::of(doc);
    let new_nums: Vec<u32> = pages
        .iter()
        .map(|(page, _)| {
            let new_num = writer.alloc_object_num();
            let numbers = &mut grafted.numbers;
            numbers.entry(page.page_ref.clone()).or_insert(new_num);
            new_num
        })
        .collect();

    for ((page, inherited), new_num) in pages.iter().zip(&new_nums) {
        let source = doc.resolve(&page.page_ref)?;
        let mut source = source.as_dict().cloned().unwrap_or_default();
        let signatures = grafted.take_signatures(&mut source);
        let mut copy = PdfDict::new();
        copy.insert(b"Type".to_vec(), PdfObject::Name(b"Page".to_vec()));
        copy.insert(
            b"Parent".to_vec(),
            PdfObject::Reference(new_pages_ref.clone()),
        );
        for key in PAGE_KEYS {
            if !signatures.is_empty() && matches!(key, b"Contents" | b"Resources") {
                continue;
            }
            let value = match source.get(key).filter(|value| !value.is_null()) {
                Some(value) => grafted.renumbered(writer, value),
                None => match inherited.as_written(key) {
                    Some(value) if key == b"Resources" => grafted.shared(writer, value),
                    Some(value) => grafted.renumbered(writer, value),
                    None => continue,
                },
            };
            copy.insert(key.to_vec(), value);
        }
        if !signatures.is_empty() {
            let resources = page.resources_ref.as_ref();
            let (resources, drawn) = grafted.draw(writer, resources, signatures);
            let mut contents = grafted.isolated_contents(writer, source.get(b"Contents"));
            contents.push(add_content(writer, drawn.as_bytes()));
            copy.insert(b"Resources".to_vec(), PdfObject::Reference(resources));
            copy.insert(b"Contents".to_vec(), PdfObject::Array(contents));
        }
        writer.objects.push((*new_num, PdfObject::Dict(copy)));
    }
    grafted.write_drawn_resources(writer);
    grafted.copy_pending(writer)?;

    Ok(new_nums.into_iter().map(new_ref).collect())
}

fn add_content(writer: &mut PdfWriter, content: &[u8]) -> PdfObject {
    let (dict, data) = make_stream(content, true);
    PdfObject::Reference(writer.add_object(PdfObject::Stream { dict, data }))
}

#[derive(PartialEq, Eq, Hash)]
enum SourceResources {
    Object(IndirectRef),
    Value(*const PdfObject),
    Missing,
}

struct DrawnResources {
    written: IndirectRef,
    others: PdfDict,
    forms: PlacedForms,
}

struct Grafted<'d> {
    doc: &'d PdfDocument,
    numbers: HashMap<IndirectRef, u32>,
    pending: Vec<(IndirectRef, u32)>,
    shared_values: HashMap<*const PdfObject, IndirectRef>,
    signature_fields: HashMap<IndirectRef, bool>,
    drawn_resources: HashMap<SourceResources, DrawnResources>,
    isolated_contents: HashMap<Vec<IndirectRef>, Vec<PdfObject>>,
}

impl<'d> Grafted<'d> {
    fn of(doc: &'d PdfDocument) -> Self {
        Self {
            doc,
            numbers: HashMap::new(),
            pending: Vec::new(),
            shared_values: HashMap::new(),
            signature_fields: HashMap::new(),
            drawn_resources: HashMap::new(),
            isolated_contents: HashMap::new(),
        }
    }

    fn held(&self, value: &PdfObject) -> Option<PdfObject> {
        match value {
            PdfObject::Reference(r) => self.doc.resolve_held(r).ok(),
            direct => Some(direct.clone()),
        }
    }

    fn held_dict(&self, value: Option<&PdfObject>) -> Option<PdfDict> {
        self.held(value?)?.as_dict().cloned()
    }

    fn is_signature(&mut self, dict: &PdfDict) -> bool {
        matches!(dict.get_name(b"Type"), Some(b"Sig" | b"DocTimeStamp"))
            || self.is_signature_field(dict)
    }

    fn is_signature_field(&mut self, field: &PdfDict) -> bool {
        let mut above = Vec::new();
        let mut field = Cow::Borrowed(field);
        let is_signature = loop {
            let field_type = field.get(b"FT").and_then(|value| self.held(value));
            if let Some(PdfObject::Name(field_type)) = field_type {
                break field_type == b"Sig";
            }
            let Some(parent) = field.get_ref(b"Parent").cloned() else {
                break false;
            };
            if let Some(known) = self.signature_fields.get(&parent) {
                break *known;
            }
            self.signature_fields.insert(parent.clone(), false);
            let parent_object = self.doc.resolve_held(&parent).ok();
            above.push(parent);
            match parent_object {
                Some(PdfObject::Dict(dict)) => field = Cow::Owned(dict),
                _ => break false,
            }
        };
        let known = above.into_iter().map(|parent| (parent, is_signature));
        self.signature_fields.extend(known);
        is_signature
    }

    fn take_signatures(&mut self, page: &mut PdfDict) -> Vec<(IndirectRef, [f64; 6])> {
        let annotations = page.get(b"Annots").and_then(|annots| self.held(annots));
        let Some(PdfObject::Array(annotations)) = annotations else {
            return Vec::new();
        };
        let (signatures, others): (Vec<_>, Vec<_>) =
            annotations.into_iter().partition(|annotation| {
                let annotation = self.held_dict(Some(annotation));
                annotation.is_some_and(|annotation| self.is_signature(&annotation))
            });
        if signatures.is_empty() {
            return Vec::new();
        }
        page.remove(b"Annots");
        if !others.is_empty() {
            page.insert(b"Annots".to_vec(), PdfObject::Array(others));
        }
        signatures
            .iter()
            .filter_map(|signature| {
                let signature = self.held_dict(Some(signature))?;
                shown_appearance(&signature, |r| self.doc.resolve_held(r).ok())
            })
            .collect()
    }

    fn draw(
        &mut self,
        writer: &mut PdfWriter,
        resources: Option<&Arc<PdfObject>>,
        placed: Vec<(IndirectRef, [f64; 6])>,
    ) -> (IndirectRef, String) {
        let source = match resources.map(Arc::as_ref) {
            Some(PdfObject::Reference(r)) => SourceResources::Object(r.clone()),
            Some(value) => SourceResources::Value(value),
            None => SourceResources::Missing,
        };
        let mut drawn_resources = match self.drawn_resources.remove(&source) {
            Some(drawn_resources) => drawn_resources,
            None => {
                let mut others = self
                    .held_dict(resources.map(Arc::as_ref))
                    .unwrap_or_default();
                let xobjects = others.remove(b"XObject");
                let xobjects = self.held_dict(xobjects.as_ref()).unwrap_or_default();
                DrawnResources {
                    written: new_ref(writer.alloc_object_num()),
                    others: self.renumbered_dict(writer, &others),
                    forms: PlacedForms::beside(self.renumbered_dict(writer, &xobjects)),
                }
            }
        };
        let drawn = placed
            .into_iter()
            .map(|(form, matrix)| {
                let form = self.renumbered_ref(writer, &form);
                drawn_resources.forms.draw(form, matrix)
            })
            .collect();
        let written = drawn_resources.written.clone();
        self.drawn_resources.insert(source, drawn_resources);
        (written, drawn)
    }

    fn write_drawn_resources(&mut self, writer: &mut PdfWriter) {
        let mut drawn: Vec<_> = self
            .drawn_resources
            .drain()
            .map(|(_, drawn)| drawn)
            .collect();
        drawn.sort_by_key(|resources| resources.written.obj_num);
        for mut resources in drawn {
            let xobjects = PdfObject::Dict(resources.forms.into_xobjects());
            resources.others.insert(b"XObject".to_vec(), xobjects);
            let written = resources.written.obj_num;
            writer
                .objects
                .push((written, PdfObject::Dict(resources.others)));
        }
    }

    fn isolated_contents(
        &mut self,
        writer: &mut PdfWriter,
        contents: Option<&PdfObject>,
    ) -> Vec<PdfObject> {
        let streams = match contents {
            Some(PdfObject::Array(streams)) => &streams[..],
            contents => contents.map_or(&[][..], std::slice::from_ref),
        };
        let source: Vec<_> = streams
            .iter()
            .filter_map(PdfObject::as_reference)
            .cloned()
            .collect();
        if let Some(written) = self.isolated_contents.get(&source) {
            return written.clone();
        }
        let read = read_page_content(
            contents,
            |r| self.doc.resolve_held(r).map(Cow::Owned),
            |dict, data| self.doc.decode_stream(dict, data),
        );
        let written = match read.and_then(|content| parse_content_stream(&content.bytes)) {
            Ok(ops) => vec![add_content(writer, &write_content(&isolated(ops, true)))],
            Err(_) => {
                let streams = match contents.and_then(|contents| self.held(contents)) {
                    Some(PdfObject::Array(streams)) => streams,
                    _ => contents.cloned().into_iter().collect(),
                };
                let streams: Vec<_> = streams
                    .iter()
                    .map(|stream| self.renumbered(writer, stream))
                    .collect();
                isolated_streams(streams, "", |content| add_content(writer, content))
            }
        };
        self.isolated_contents.insert(source, written.clone());
        written
    }

    fn shared(&mut self, writer: &mut PdfWriter, value: &Arc<PdfObject>) -> PdfObject {
        if value.as_reference().is_some() {
            return self.renumbered(writer, value);
        }
        let node_value = Arc::as_ptr(value);
        if let Some(written) = self.shared_values.get(&node_value) {
            return PdfObject::Reference(written.clone());
        }
        let copy = self.renumbered(writer, value);
        let written = writer.add_object(copy);
        self.shared_values.insert(node_value, written.clone());
        PdfObject::Reference(written)
    }

    fn renumbered_ref(&mut self, writer: &mut PdfWriter, r: &IndirectRef) -> IndirectRef {
        new_ref(*self.numbers.entry(r.clone()).or_insert_with(|| {
            let new_num = writer.alloc_object_num();
            self.pending.push((r.clone(), new_num));
            new_num
        }))
    }

    fn renumbered(&mut self, writer: &mut PdfWriter, obj: &PdfObject) -> PdfObject {
        match obj {
            PdfObject::Reference(r) => PdfObject::Reference(self.renumbered_ref(writer, r)),
            PdfObject::Dict(dict) if self.is_signature(dict) => PdfObject::Null,
            PdfObject::Dict(dict) => PdfObject::Dict(self.renumbered_dict(writer, dict)),
            PdfObject::Array(items) => PdfObject::Array(
                items
                    .iter()
                    .map(|item| self.renumbered(writer, item))
                    .collect(),
            ),
            PdfObject::Stream { dict, data } => PdfObject::Stream {
                dict: self.renumbered_dict(writer, dict),
                data: data.clone(),
            },
            other => other.clone(),
        }
    }

    fn renumbered_dict(&mut self, writer: &mut PdfWriter, dict: &PdfDict) -> PdfDict {
        let mut renumbered = PdfDict::new();
        for (key, value) in dict.iter() {
            renumbered.insert(key.clone(), self.renumbered(writer, value));
        }
        renumbered
    }

    fn copy_pending(&mut self, writer: &mut PdfWriter) -> Result<()> {
        while let Some((source, new_num)) = self.pending.pop() {
            let object = self.doc.resolve_held(&source)?;
            let is_catalog = self.doc.catalog_ref() == Some(&source)
                || object
                    .as_dict()
                    .is_some_and(|dict| dict.get_name(b"Type") == Some(b"Catalog"));
            let copy = if is_catalog || object.as_dict().is_some_and(is_page_tree_node) {
                PdfObject::Null
            } else {
                self.renumbered(writer, &object)
            };
            writer.objects.push((new_num, copy));
        }
        Ok(())
    }
}

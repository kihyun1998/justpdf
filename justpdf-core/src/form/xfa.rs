use std::borrow::Cow;
use std::collections::HashSet;

use crate::annot::redact::resolve_entry;
use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::parser::PdfDocument;
use crate::writer::DocumentModifier;
use crate::writer::page_tree::Objects;
use crate::writer::page_uses::{Place, Reader};

#[derive(Default)]
pub(crate) struct XfaRemoval {
    pub(crate) entries: Vec<Place>,
    pub(crate) values: Vec<PdfObject>,
    pub(crate) streams: HashSet<u32>,
}

impl XfaRemoval {
    pub(crate) fn of(
        modifier: &DocumentModifier,
        objects: Objects<'_>,
        source: &PdfDocument,
    ) -> Result<Self> {
        let mut removal = Self::default();
        removal.add_held(&Reader::new(modifier, objects))?;
        removal.add_source(source)?;
        Ok(removal)
    }

    fn add_held(&mut self, reader: &Reader<'_>) -> Result<()> {
        let objects = reader.objects();
        let catalog = reader.at(&Place::object(reader.modifier().catalog_ref().obj_num));
        let form = catalog.and_then(|catalog| {
            let form = reader.entry(&catalog, b"AcroForm")?;
            Some((catalog.place.clone()?, form.place.clone()?, catalog, form))
        });
        let Some((catalog_place, form_place, catalog, form)) = form else {
            return Ok(());
        };
        let Some((form, xfa)) = form.dict().and_then(|form| Some((form, form.get(b"XFA")?))) else {
            return Ok(());
        };
        self.streams = streams_of(xfa, |r| {
            Ok(Cow::Borrowed(objects.named(r).unwrap_or(&PdfObject::Null)))
        })?;
        let needs_rendering = reader.entry(&catalog, b"NeedsRendering");
        let needs_rendering = needs_rendering.and_then(|entry| entry.value.as_bool());
        if !self.streams.is_empty()
            && needs_rendering == Some(true)
            && !has_a_field_beside_signatures(objects, form)
        {
            return Err(JustPdfError::AnnotationError {
                detail: "the form exists only as XFA, which applying redactions removes: \
                         /NeedsRendering is true and the AcroForm has no field but signatures"
                    .into(),
            });
        }
        self.entries = vec![
            form_place.entry(b"XFA"),
            catalog_place.entry(b"NeedsRendering"),
        ];
        self.values.push(xfa.clone());
        Ok(())
    }

    fn add_source(&mut self, source: &PdfDocument) -> Result<()> {
        let catalog = source.catalog_ref().cloned().map(PdfObject::Reference);
        let catalog = resolve_entry(source, catalog.as_ref())?;
        let form = catalog.as_dict().and_then(|dict| dict.get(b"AcroForm"));
        let form = resolve_entry(source, form)?;
        if let Some(xfa) = form.as_dict().and_then(|form| form.get(b"XFA")) {
            let streams = streams_of(xfa, |r| source.resolve_held(r).map(Cow::Owned))?;
            self.streams.extend(streams);
            self.values.push(xfa.clone());
        }
        Ok(())
    }
}

fn streams_of<'v>(
    xfa: &PdfObject,
    resolve: impl Fn(&IndirectRef) -> Result<Cow<'v, PdfObject>>,
) -> Result<HashSet<u32>> {
    let mut streams = HashSet::new();
    let mut seen = HashSet::new();
    let mut pending = vec![xfa.clone()];
    while let Some(value) = pending.pop() {
        match value {
            PdfObject::Array(items) => pending.extend(items),
            PdfObject::Reference(r) if seen.insert(r.clone()) => {
                let value = resolve(&r)?;
                if value.is_stream() {
                    streams.insert(r.obj_num);
                } else {
                    pending.push(value.into_owned());
                }
            }
            _ => {}
        }
    }
    Ok(streams)
}

fn has_a_field_beside_signatures(objects: Objects<'_>, form: &PdfDict) -> bool {
    let listed = |dict: &PdfDict, key: &[u8]| {
        let items = dict.get(key).and_then(|items| objects.resolved(items));
        let items = items.and_then(PdfObject::as_array).unwrap_or_default();
        let fields = items.iter().filter_map(PdfObject::as_reference);
        fields.cloned().collect::<Vec<IndirectRef>>()
    };
    let mut seen = HashSet::new();
    let mut pending = listed(form, b"Fields");
    while let Some(field) = pending.pop() {
        let Some(dict) = objects.named(&field).and_then(PdfObject::as_dict) else {
            continue;
        };
        let kind = dict.get(b"FT").and_then(|kind| objects.resolved(kind));
        if matches!(
            kind.and_then(PdfObject::as_name),
            Some(b"Tx" | b"Btn" | b"Ch")
        ) {
            return true;
        }
        if seen.insert(field) {
            pending.extend(listed(dict, b"Kids"));
        }
    }
    false
}

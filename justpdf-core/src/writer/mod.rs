pub mod clean;
pub mod compress;
pub mod document;
pub mod encode;
pub(crate) mod image;
pub(crate) mod incremental;
pub(crate) mod jpeg;
pub mod linearize;
pub mod merge;
pub mod modify;
pub mod object_stream;
pub(crate) mod originals;
pub mod page;
pub(crate) mod page_tree;
pub(crate) mod page_uses;
pub mod serialize;

pub use clean::{CleanStats, clean_objects};
pub use compress::{AnalyzeResult, CompressOptions, CompressStats, analyze_pdf, compress_pdf};
pub use document::{DocumentBuilder, embed_jpeg, embed_png, embed_rgb};
pub use encode::{encode_flate, make_stream};
pub use linearize::linearize as linearize_pdf;
pub use merge::{DocumentMerger, merge_documents};
pub use modify::{DocumentModifier, UnreadableObject, incremental_save};
pub use object_stream::pack_object_streams;
pub use page::PageBuilder;
pub use serialize::{serialize_pdf, serialize_pdf_encrypted};

use crate::error::Result;
use crate::object::{IndirectRef, PdfObject};

use std::collections::HashMap;
use std::path::Path;

/// Low-level PDF writer that accumulates indirect objects and serializes them
/// into a valid PDF byte stream.
pub struct PdfWriter {
    /// Stored indirect objects: (object number, object).
    pub objects: Vec<(u32, PdfObject)>,
    /// Next available object number.
    pub(crate) next_obj_num: u32,
    /// PDF version as (major, minor), e.g. (1, 7).
    pub version: (u8, u8),
    /// Generation number of each held object whose generation is not 0.
    pub(crate) generations: HashMap<u32, u16>,
}

impl PdfWriter {
    /// Create a new writer with default PDF 1.7 version.
    pub fn new() -> Self {
        Self {
            objects: Vec::new(),
            next_obj_num: 1,
            version: (1, 7),
            generations: HashMap::new(),
        }
    }

    /// Allocate the next object number without adding an object.
    /// Useful for forward references.
    pub fn alloc_object_num(&mut self) -> u32 {
        let num = self.next_obj_num;
        self.next_obj_num += 1;
        num
    }

    /// Add an object, assigning it the next available object number.
    /// Returns an `IndirectRef` that can be used to reference this object.
    pub fn add_object(&mut self, obj: PdfObject) -> IndirectRef {
        let num = self.alloc_object_num();
        self.objects.push((num, obj));
        IndirectRef {
            obj_num: num,
            gen_num: 0,
        }
    }

    /// Set (or replace) an object at a specific object number.
    /// If an object with this number already exists, it is replaced and keeps
    /// its generation; otherwise the object is generation 0 and later
    /// `add_object`/`alloc_object_num` numbers start above it.
    pub fn set_object(&mut self, obj_num: u32, obj: PdfObject) {
        if let Some(entry) = self.objects.iter_mut().find(|(n, _)| *n == obj_num) {
            entry.1 = obj;
        } else {
            self.objects.push((obj_num, obj));
            self.generations.remove(&obj_num);
            self.next_obj_num = self.next_obj_num.max(obj_num.saturating_add(1));
        }
    }

    /// Generation number the held object `obj_num` is written at: its source
    /// generation when `DocumentModifier::from_document` copied it, 0 otherwise.
    pub(crate) fn generation(&self, obj_num: u32) -> u16 {
        generation_of(&self.generations, obj_num)
    }

    /// Reference to object `obj_num` at the generation it is written at.
    pub(crate) fn reference_to(&self, obj_num: u32) -> IndirectRef {
        IndirectRef {
            obj_num,
            gen_num: self.generation(obj_num),
        }
    }

    /// Serialize all objects into a complete PDF byte stream. The trailer's
    /// `/Root` refers to `catalog_ref`'s object at the generation the writer
    /// writes it at, whatever `catalog_ref`'s generation.
    pub fn write_to_bytes(&self, catalog_ref: &IndirectRef) -> Result<Vec<u8>> {
        serialize::serialize_writer(self, catalog_ref.obj_num, None)
    }

    /// Serialize and write to a file.
    pub fn write_to_file(&self, path: &Path, catalog_ref: &IndirectRef) -> Result<()> {
        let bytes = self.write_to_bytes(catalog_ref)?;
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

/// Generation number of `obj_num` in `generations`, 0 when absent.
pub(crate) fn generation_of(generations: &HashMap<u32, u16>, obj_num: u32) -> u16 {
    generations.get(&obj_num).copied().unwrap_or(0)
}

impl Default for PdfWriter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::PdfObject;

    #[test]
    fn test_add_object_increments_refs() {
        let mut writer = PdfWriter::new();

        let ref1 = writer.add_object(PdfObject::Integer(1));
        assert_eq!(ref1.obj_num, 1);
        assert_eq!(ref1.gen_num, 0);

        let ref2 = writer.add_object(PdfObject::Integer(2));
        assert_eq!(ref2.obj_num, 2);
        assert_eq!(ref2.gen_num, 0);

        let ref3 = writer.add_object(PdfObject::Integer(3));
        assert_eq!(ref3.obj_num, 3);
        assert_eq!(ref3.gen_num, 0);

        assert_eq!(writer.objects.len(), 3);
    }

    #[test]
    fn test_alloc_object_num() {
        let mut writer = PdfWriter::new();
        let num = writer.alloc_object_num();
        assert_eq!(num, 1);

        let ref1 = writer.add_object(PdfObject::Null);
        assert_eq!(ref1.obj_num, 2);
    }

    #[test]
    fn test_set_object_at_a_new_number_is_not_reused() {
        let mut writer = PdfWriter::new();
        writer.set_object(5, PdfObject::Integer(5));
        let r = writer.add_object(PdfObject::Integer(6));
        assert_eq!(r.obj_num, 6);
        writer.set_object(3, PdfObject::Integer(3));
        assert_eq!(writer.add_object(PdfObject::Null).obj_num, 7);
    }

    #[test]
    fn test_set_object_replaces() {
        let mut writer = PdfWriter::new();
        let r = writer.add_object(PdfObject::Integer(10));
        writer.set_object(r.obj_num, PdfObject::Integer(20));

        assert_eq!(writer.objects.len(), 1);
        assert_eq!(writer.objects[0].1, PdfObject::Integer(20));
    }

    #[test]
    fn test_set_object_new() {
        let mut writer = PdfWriter::new();
        writer.set_object(5, PdfObject::Integer(50));
        assert_eq!(writer.objects.len(), 1);
        assert_eq!(writer.objects[0].0, 5);
    }
}

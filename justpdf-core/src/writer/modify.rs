//! Document modification: load existing PDF, modify, and save.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::error::Result;
use crate::font::{Font, FontEmbedding, FontProgram, FontRegistry};
use crate::form::detach::{Detached, PageAnnotations};
use crate::form::xfa::XfaRemoval;
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::TreeStep;
use crate::parser::PdfDocument;
use crate::writer::PdfWriter;
use crate::writer::originals::{ErasedOriginals, OriginalRemoval, PageChange};
use crate::writer::page::PageBuilder;
use crate::writer::page_tree::{MovedResources, Objects, PageTree, positions};
use crate::writer::page_uses::{ListedPage, PageUses, Place, listed_pages};

/// Modifier for existing PDF documents.
/// Loads all objects from a PdfDocument, allows modification, then saves.
pub struct DocumentModifier {
    writer: PdfWriter,
    /// Object number of the catalog.
    catalog_num: u32,
    /// Object number of the document info dictionary, when there is one.
    info_num: Option<u32>,
    /// First element of the source trailer's `/ID`, empty when absent.
    source_file_id: Vec<u8>,
    /// The source's security state and `/Encrypt` dictionary, when the source
    /// is encrypted.
    source_encryption: Option<(crate::crypto::SecurityState, Option<PdfDict>)>,
    /// Encryption applied by `build`.
    encryption: Encryption,
    /// Fonts registered as `Font` handles, written before every output.
    fonts: FontRegistry,
    signed_rewrite: SignedRewrite,
    allows_invalidating_signatures: bool,
    redactions_applied: bool,
    page_was_copied: bool,
    replaced_content: HashSet<u32>,
    annotation_content: HashSet<u32>,
    kept_originals: HashSet<Place>,
    page_uses: PageUses,
    source_object_streams: HashSet<u32>,
    unreadable_objects: Vec<UnreadableObject>,
}

/// An object of the source document that could not be read, which
/// [`DocumentModifier::from_document`] left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableObject {
    pub obj_num: u32,
    pub gen_num: u16,
    /// The message of the error that reading it returned.
    pub error: String,
}

#[derive(Clone, Copy)]
pub(crate) struct SignedRewrite {
    append_only: bool,
}

impl SignedRewrite {
    pub(crate) fn of(doc: &PdfDocument) -> Self {
        Self {
            append_only: crate::sign::signatures_append_only(doc),
        }
    }

    pub(crate) fn check(self, allowed: bool) -> Result<()> {
        if self.append_only && !allowed {
            return Err(crate::error::JustPdfError::SignedDocument);
        }
        Ok(())
    }
}

pub(crate) struct AnnotationRemoval {
    detached: Detached,
    content: HashSet<u32>,
}

impl AnnotationRemoval {
    pub(crate) fn remaining(&self, annotations: &[PdfObject]) -> Vec<PdfObject> {
        self.detached.remaining(annotations)
    }
}

/// Encryption applied by [`DocumentModifier::build`].
enum Encryption {
    /// Written without encryption.
    None,
    /// Encrypted with a new configuration (`set_encryption`).
    New(crate::crypto::EncryptionConfig),
    /// Encrypted as the source is (`preserve_encryption`).
    Source,
}

impl DocumentModifier {
    /// Create a modifier from an existing PdfDocument.
    /// Copies all objects from the document into the writer, except the
    /// trailer's `/Encrypt` dictionary and those that cannot be read, which
    /// [`unreadable_objects`](Self::unreadable_objects) lists; each keeps its
    /// generation number, which `build`, `build_with_xref_stream` and
    /// `incremental_save` write it at.
    /// Objects added later are generation 0. An encrypted document must be
    /// authenticated first (`JustPdfError::EncryptedDocument` otherwise).
    /// Whether the source's `/AcroForm /SigFlags` has AppendOnly set is read
    /// here, once, for `build`, `build_with_xref_stream` and `save`.
    pub fn from_document(doc: &PdfDocument) -> Result<Self> {
        if doc.is_encrypted() && !doc.is_authenticated() {
            return Err(crate::error::JustPdfError::EncryptedDocument);
        }
        let mut writer = PdfWriter::new();
        writer.version = doc.version;

        let catalog_num = doc.catalog_ref().map_or(1, |r| r.obj_num);
        let info_num = doc.trailer().get_ref(b"Info").map(|r| r.obj_num);

        // Copy all objects; new numbers start above every number the source uses
        let max_obj = doc.object_refs().map(|r| r.obj_num).max().unwrap_or(0);
        let mut unreadable_objects = Vec::new();
        for (iref, resolved) in source_objects(doc) {
            match resolved {
                Ok(obj) => writer.objects.push((iref.obj_num, obj)),
                Err(e) => unreadable_objects.push(UnreadableObject {
                    obj_num: iref.obj_num,
                    gen_num: iref.gen_num,
                    error: e.to_string(),
                }),
            }
        }
        unreadable_objects.sort_unstable_by_key(|object| object.obj_num);
        writer.generations = doc
            .object_refs()
            .filter(|r| r.gen_num != 0)
            .map(|r| (r.obj_num, r.gen_num))
            .collect();
        writer.next_obj_num = max_obj + 1;
        let source_object_streams = object_stream_numbers(&writer.objects).collect();

        Ok(Self {
            writer,
            catalog_num,
            info_num,
            source_file_id: doc.extract_file_id(),
            source_encryption: doc
                .security_state()
                .map(|state| (state.clone(), source_encrypt_dict(doc))),
            encryption: Encryption::None,
            fonts: FontRegistry::new(),
            signed_rewrite: SignedRewrite::of(doc),
            allows_invalidating_signatures: false,
            redactions_applied: false,
            page_was_copied: false,
            replaced_content: HashSet::new(),
            annotation_content: HashSet::new(),
            kept_originals: HashSet::new(),
            page_uses: PageUses::default(),
            source_object_streams,
            unreadable_objects,
        })
    }

    /// The source's objects that could not be read, by object number. They are
    /// not in the modifier, so a reference to one reads as null in what
    /// `build`, `build_with_xref_stream` and `save` write;
    /// `incremental_save` keeps their original bytes. Empty when every object
    /// was read. The trailer's `/Encrypt` dictionary is never listed.
    pub fn unreadable_objects(&self) -> &[UnreadableObject] {
        &self.unreadable_objects
    }

    /// Register `program` on this document, subset to the glyphs drawn with
    /// it when the document is written.
    pub fn add_font(&mut self, program: &FontProgram) -> Font {
        self.add_font_with(program, FontEmbedding::Subset)
    }

    /// Register `program` on this document, embedded as `embedding` says.
    pub fn add_font_with(&mut self, program: &FontProgram, embedding: FontEmbedding) -> Font {
        self.fonts
            .add_embedded(&mut self.writer, program, embedding)
    }

    /// Add a standard Type1 font declared `/WinAnsiEncoding` (except `Symbol`
    /// and `ZapfDingbats`). Adding the same font again returns the same `Font`.
    pub fn add_standard_font(&mut self, base_font: &str) -> Font {
        self.fonts.add_standard(&mut self.writer, base_font)
    }

    /// The characters drawn so far with a font of this document that has no
    /// glyph for them: drawn as `?` in a standard font, or as `.notdef` in an
    /// embedded one.
    pub fn missing_chars(&self) -> BTreeSet<char> {
        self.fonts.missing_chars()
    }

    /// Write every registered embedded font from the characters drawn so far.
    fn write_fonts(&mut self) {
        self.fonts.write(&mut self.writer);
    }

    /// Get a reference to the internal writer for low-level modifications.
    pub fn writer(&mut self) -> &mut PdfWriter {
        self.page_uses.forget_all();
        &mut self.writer
    }

    /// Reference to the catalog at the generation `build` writes it at — the
    /// trailer's `/Root`.
    pub fn catalog_ref(&self) -> IndirectRef {
        self.writer.reference_to(self.catalog_num)
    }

    /// Replace an object at a given object number.
    pub fn set_object(&mut self, obj_num: u32, obj: PdfObject) {
        self.page_uses.forget(obj_num);
        self.writer.set_object(obj_num, obj);
    }

    /// Add a new object and return its reference.
    pub fn add_object(&mut self, obj: PdfObject) -> IndirectRef {
        let added = self.writer.add_object(obj);
        self.page_uses.forget(added.obj_num);
        added
    }

    /// Find an object by object number (public accessor).
    pub fn find_object_pub(&self, obj_num: u32) -> Option<&PdfObject> {
        self.find_object(obj_num)
    }

    pub(crate) fn reference_to(&self, obj_num: u32) -> IndirectRef {
        self.writer.reference_to(obj_num)
    }

    pub(crate) fn find_referenced(&self, r: &IndirectRef) -> Option<&PdfObject> {
        self.find_object(r.obj_num)
            .filter(|_| self.writer.generation(r.obj_num) == r.gen_num)
    }

    /// Delete a page by index (0-based), as `collect_pages` numbers the pages.
    /// `PageOutOfRange` past the last page; an error leaves the document
    /// unchanged. The page object stays until `garbage_collect`, and while a
    /// bookmark or a link refers to it.
    ///
    /// Like the other page edits, this returns `InvalidObject` after
    /// [`pack_object_streams`](Self::pack_object_streams), and for a page tree
    /// whose pages cannot be counted for certain: a node or page of it cannot be
    /// read, and the `/Count` of its root is missing or is not the number of
    /// pages found, the unreadable one counted as one page.
    pub fn delete_page(&mut self, page_index: usize) -> Result<()> {
        let tree = self.page_tree()?;
        let moved = tree.delete(&mut self.writer, page_index)?;
        self.follow_moved_resources(&moved);
        Ok(())
    }

    /// Insert a new page before the page at `page_index`, in the same node of
    /// the page tree, or after the last page where `page_index` is the number
    /// of pages. The page is shown as it was built, whatever `/Rotate` or
    /// `/CropBox` that node has.
    ///
    /// `PageOutOfRange` past that, `FontError` when the page draws with a
    /// `Font` registered on a different document, and `InvalidObject` as for
    /// [`delete_page`](Self::delete_page); an error leaves the document
    /// unchanged.
    pub fn insert_page(&mut self, page_index: usize, page: PageBuilder) -> Result<()> {
        if !page
            .font_entries()
            .iter()
            .all(|entry| self.fonts.owns(entry))
        {
            return Err(crate::error::JustPdfError::FontError {
                detail: "the page draws with a font registered on a different document".into(),
            });
        }
        let tree = self.page_tree()?;
        let moved = tree.insert(&mut self.writer, page_index, page)?;
        self.follow_moved_resources(&moved);
        Ok(())
    }

    /// Reorder pages. `order` names every page once, by its 0-based index in
    /// the current order: `[2, 0, 1]` puts the third page first. To keep some
    /// of the pages, use [`select_pages`](Self::select_pages).
    ///
    /// The pages then hang directly under the root of the page tree, each with
    /// the `/Resources`, `/MediaBox`, `/CropBox` and `/Rotate` it inherited.
    ///
    /// `PageOutOfRange` for an index past the last page and `InvalidObject`
    /// for one that is missing or there twice, for a page dictionary written
    /// directly in a `/Kids`, and as for [`delete_page`](Self::delete_page); an
    /// error leaves the document unchanged.
    pub fn reorder_pages(&mut self, order: &[usize]) -> Result<()> {
        let tree = self.page_tree()?;
        let rebuilt = tree.reorder(&mut self.writer, order)?;
        self.page_was_copied |= rebuilt.copied_a_page;
        self.follow_moved_resources(&rebuilt.moved_resources);
        Ok(())
    }

    /// Keep the pages at the 0-based indices `pages`, in the order given, and
    /// remove the page objects of the others. An index given twice gives two
    /// pages. The page tree is rebuilt as by
    /// [`reorder_pages`](Self::reorder_pages).
    ///
    /// What only a removed page used stays until
    /// [`garbage_collect`](Self::garbage_collect). Bookmarks and links to a
    /// removed page stay and lead nowhere. This is no means of hiding content:
    /// form field values, bookmark titles and the like of the removed pages
    /// stay in the document.
    ///
    /// `PageOutOfRange` for an index past the last page and `InvalidObject`
    /// where `pages` is empty or names a page that cannot be read, for a page
    /// dictionary written directly in a `/Kids`, and as for
    /// [`delete_page`](Self::delete_page); an error leaves the document unchanged.
    pub fn select_pages(&mut self, pages: &[usize]) -> Result<()> {
        let tree = self.page_tree()?;
        let rebuilt = tree.select(&mut self.writer, pages)?;
        self.page_was_copied |= rebuilt.copied_a_page;
        self.follow_moved_resources(&rebuilt.moved_resources);
        let left_out = rebuilt.left_out;
        let catalog_num = self.catalog_num;
        self.writer
            .objects
            .retain(|(num, _)| *num == catalog_num || !left_out.contains(num));
        Ok(())
    }

    /// Set or update a metadata field in the Info dictionary.
    pub fn set_info(&mut self, key: &[u8], value: &str) {
        let info_num = match self.info_num {
            Some(num) => num,
            None => {
                let num = self.writer.alloc_object_num();
                self.info_num = Some(num);
                num
            }
        };

        // Get or create info dict
        let info_obj = self
            .find_object(info_num)
            .cloned()
            .unwrap_or(PdfObject::Dict(PdfDict::new()));

        if let PdfObject::Dict(mut info_dict) = info_obj {
            info_dict.insert(key.to_vec(), PdfObject::String(value.as_bytes().to_vec()));
            self.writer.set_object(info_num, PdfObject::Dict(info_dict));
        }
    }

    /// Perform garbage collection: remove unreachable objects.
    ///
    /// Traverses all objects reachable from the catalog (and info dict),
    /// then removes any objects that are not reachable.
    pub fn garbage_collect(&mut self) {
        let reachable = self.reachable_objects();
        self.writer
            .objects
            .retain(|(num, _)| reachable.contains(num));
    }

    pub(crate) fn listed_pages(&self) -> Result<Vec<ListedPage>> {
        self.with_objects(|objects| listed_pages(objects, &self.find_pages_ref()?))
    }

    pub(crate) fn value_at(&self, place: &Place) -> Option<&PdfObject> {
        place.value_in(self.find_object(place.object)?)
    }

    fn with_objects<T>(&self, read: impl FnOnce(Objects<'_>) -> T) -> T {
        let positions = positions(&self.writer);
        read(Objects {
            writer: &self.writer,
            positions: &positions,
        })
    }

    fn with_page_uses<T>(
        &mut self,
        read: impl FnOnce(&Self, Objects<'_>, &mut PageUses) -> T,
    ) -> T {
        let mut page_uses = std::mem::take(&mut self.page_uses);
        let value = self.with_objects(|objects| read(self, objects, &mut page_uses));
        self.page_uses = page_uses;
        value
    }

    pub(crate) fn resources_place(
        &self,
        pages: &[ListedPage],
        page: &IndirectRef,
    ) -> Option<Place> {
        if let Some(listed) = pages.iter().find(|listed| listed.page_ref == *page) {
            return listed.resources.clone();
        }
        let mut seen = HashSet::new();
        let mut node = page;
        while seen.insert(node.obj_num) {
            let dict = self.find_referenced(node)?.as_dict()?;
            if dict.contains_key(b"Resources") {
                return Some(Place::object(node.obj_num).entry(b"Resources"));
            }
            node = dict.get_ref(b"Parent")?;
        }
        None
    }

    pub(crate) fn erased_originals(&mut self, change: &PageChange<'_>) -> Result<ErasedOriginals> {
        self.with_page_uses(|modifier, objects, page_uses| {
            ErasedOriginals::of(modifier, objects, page_uses, change)
        })
    }

    pub(crate) fn remove_replaced_content(
        &mut self,
        replaced: &[PdfObject],
        erased: &[PdfObject],
        originals: OriginalRemoval,
    ) {
        self.record_replaced_content(replaced, erased);
        self.remove_originals(originals);
        self.drop_unreachable_replaced_content();
    }

    fn remove_originals(&mut self, originals: OriginalRemoval) {
        self.record_replaced_content(&[], &originals.erased);
        originals.apply(&mut self.writer);
        self.kept_originals.extend(originals.kept);
    }

    fn follow_moved_resources(&mut self, moved: &MovedResources) {
        let kept = std::mem::take(&mut self.kept_originals).into_iter();
        self.kept_originals = kept.map(|place| place.after_the_move_of(moved)).collect();
    }

    fn remove_originals_no_longer_used(&mut self) -> Result<()> {
        if self.kept_originals.is_empty() || self.has_packed_objects() {
            return Ok(());
        }
        let pages = self.listed_pages()?;
        let removal = self.with_page_uses(|modifier, objects, page_uses| {
            let kept = &modifier.kept_originals;
            OriginalRemoval::of_unused(modifier, objects, page_uses, &pages, kept)
        })?;
        self.kept_originals.clear();
        self.remove_originals(removal);
        Ok(())
    }

    fn prepare_output(&mut self) -> Result<()> {
        self.remove_originals_no_longer_used()?;
        self.drop_unreachable_replaced_content();
        self.write_fonts();
        Ok(())
    }

    fn record_replaced_content(&mut self, replaced: &[PdfObject], erased: &[PdfObject]) {
        let mut named = Vec::new();
        for entry in erased {
            collect_references(entry, &mut named);
        }
        let objects = self.objects_by_number();
        let mut numbers = reachable_from(&objects, named);
        let mut pending: Vec<&PdfObject> = replaced.iter().collect();
        while let Some(item) = pending.pop() {
            match item {
                PdfObject::Reference(r) if numbers.insert(r.obj_num) => {
                    pending.extend(objects.get(&r.obj_num).copied());
                }
                PdfObject::Array(items) => pending.extend(items),
                _ => {}
            }
        }
        self.replaced_content.extend(numbers);
        self.replaced_content.extend(&self.source_object_streams);
    }

    pub(crate) fn annotation_removal(
        &self,
        doc: &PdfDocument,
        annotations: &[PdfObject],
        kept: &[PdfObject],
        page: &IndirectRef,
    ) -> Result<AnnotationRemoval> {
        let positions = positions(&self.writer);
        let objects = Objects {
            writer: &self.writer,
            positions: &positions,
        };
        let mut shown = annotations_of_other_pages(objects, &self.find_pages_ref()?, page)?;
        shown.add_placed(objects, kept);
        let mut removed = PageAnnotations::default();
        let is_shown = |entry: &&PdfObject| {
            let named = entry.as_reference();
            named.is_some_and(|r| shown.numbers.contains(&r.obj_num))
        };
        for entry in annotations.iter().filter(|entry| !is_shown(entry)) {
            removed.add(objects, entry);
        }
        let detached = Detached::of(objects, &self.catalog_ref(), &removed, &shown);

        let mut pending: Vec<u32> = detached.affected.iter().copied().collect();
        for entry in annotations {
            collect_references(entry, &mut pending);
        }
        let content = reached_from(pending, |num, pending| {
            let source = doc.resolve_without_data(&self.writer.reference_to(num));
            let versions = [objects.numbered(num), source.as_ref().ok()];
            let versions = versions.into_iter().flatten();
            if versions.clone().any(|v| objects.is_page_or_catalog(v)) {
                return false;
            }
            versions.for_each(|version| collect_references(version, pending));
            true
        });
        Ok(AnnotationRemoval { detached, content })
    }

    pub(crate) fn remove_annotations(&mut self, removal: AnnotationRemoval) {
        let mut detached = removal.detached;
        for &num in detached.rewritten.keys().chain(&detached.removed) {
            self.page_uses.forget(num);
        }
        for (num, object) in &mut self.writer.objects {
            if let Some(rewritten) = detached.rewritten.remove(num) {
                *object = rewritten;
            }
        }
        self.writer
            .objects
            .retain(|(num, _)| !detached.removed.contains(num));
        self.annotation_content.extend(removal.content);
    }

    pub(crate) fn xfa_removal(&self, doc: &PdfDocument) -> Result<XfaRemoval> {
        self.with_objects(|objects| XfaRemoval::of(self, objects, doc))
    }

    pub(crate) fn remove_xfa(&mut self, removal: XfaRemoval) {
        if removal.values.is_empty() {
            return;
        }
        self.record_replaced_content(&[], &removal.values);
        for place in &removal.entries {
            let mut objects = self.writer.objects.iter_mut();
            if let Some((_, object)) = objects.find(|(num, _)| *num == place.object) {
                place.remove_from(object);
            }
        }
        self.writer
            .objects
            .retain(|(num, _)| !removal.streams.contains(num));
        let changed = removal.entries.iter().map(|place| place.object);
        for num in changed.chain(removal.streams) {
            self.page_uses.forget(num);
        }
    }

    fn drop_unreachable_replaced_content(&mut self) {
        let has_none = self.replaced_content.is_empty() && self.annotation_content.is_empty();
        if has_none || self.has_packed_objects() {
            return;
        }
        let objects = self.objects_by_number();
        let mut unshown = Vec::new();
        let mut reachable = reached_from(self.roots(), |num, pending| {
            if let Some(object) = objects.get(&num) {
                each_reference(object, true, &mut |num, is_shown| {
                    let found = if is_shown {
                        &mut *pending
                    } else {
                        &mut unshown
                    };
                    found.push(num);
                });
            }
            true
        });
        let only_unshown = reached_from(unshown, |num, pending| {
            let is_new = !reachable.contains(&num) && !self.annotation_content.contains(&num);
            if is_new && let Some(object) = objects.get(&num) {
                collect_references(object, pending);
            }
            is_new
        });
        reachable.extend(only_unshown);
        for content in [&mut self.replaced_content, &mut self.annotation_content] {
            self.writer
                .objects
                .retain(|(num, _)| !content.contains(num) || reachable.contains(num));
            content.retain(|num| reachable.contains(num));
        }
    }

    fn objects_by_number(&self) -> HashMap<u32, &PdfObject> {
        let mut objects = HashMap::with_capacity(self.writer.objects.len());
        for (num, obj) in &self.writer.objects {
            objects.entry(*num).or_insert(obj);
        }
        objects
    }

    fn roots(&self) -> Vec<u32> {
        let mut roots = vec![self.catalog_num];
        roots.extend(self.info_num);
        roots
    }

    fn reachable_objects(&self) -> HashSet<u32> {
        reachable_from(&self.objects_by_number(), self.roots())
    }

    /// Encrypt the document written by `build` with `config`.
    ///
    /// The trailer `/ID` keeps the source's first element as the permanent
    /// identifier and gets a new random changing identifier; a source without
    /// a usable `/ID` gets a new random identifier in both elements.
    ///
    /// Replaces an earlier `preserve_encryption`.
    pub fn set_encryption(&mut self, config: crate::crypto::EncryptionConfig) {
        self.encryption = Encryption::New(config);
    }

    /// Encrypt the document written by `build` as the source document is:
    /// with the source's `/Encrypt` dictionary and file key, so the source's
    /// user and owner passwords both open it. The trailer `/ID` keeps the
    /// source's first element and gets a new random changing identifier. An
    /// unencrypted source is written unencrypted.
    ///
    /// Replaces an earlier `set_encryption`.
    pub fn preserve_encryption(&mut self) {
        self.encryption = Encryption::Source;
    }

    pub(crate) fn has_packed_objects(&self) -> bool {
        object_stream_numbers(&self.writer.objects)
            .any(|num| !self.source_object_streams.contains(&num))
    }

    pub(crate) fn page_was_copied(&self) -> bool {
        self.page_was_copied
    }

    pub(crate) fn mark_redactions_applied(&mut self) {
        self.redactions_applied = true;
    }

    /// Let `build`, `build_with_xref_stream` and `save` rewrite a document
    /// whose `/AcroForm /SigFlags` has AppendOnly set, which invalidates its
    /// signatures.
    pub fn allow_invalidating_signatures(&mut self) {
        self.allows_invalidating_signatures = true;
    }

    /// Serialize to PDF bytes, encrypted when `set_encryption` or
    /// `preserve_encryption` was called. Returns `SignedDocument` when the
    /// source's `/AcroForm /SigFlags` has AppendOnly set and
    /// `allow_invalidating_signatures` was not called, and `AnnotationError`
    /// when a page that
    /// [`apply_redactions`](crate::annot::redact::apply_redactions) found to
    /// use what it erased elsewhere can no longer be read.
    pub fn build(mut self) -> Result<Vec<u8>> {
        self.signed_rewrite
            .check(self.allows_invalidating_signatures)?;
        self.prepare_output()?;
        let config = match std::mem::replace(&mut self.encryption, Encryption::None) {
            Encryption::New(config) => config,
            Encryption::Source if self.source_encryption.is_some() => {
                return self.build_with_source_encryption();
            }
            Encryption::None | Encryption::Source => {
                return crate::writer::serialize::serialize_writer(
                    &self.writer,
                    self.catalog_num,
                    self.info_num,
                );
            }
        };
        let (permanent_id, changing_id) = if self.source_file_id.is_empty() {
            let id = crate::crypto::random_file_id()?;
            (id.clone(), id)
        } else {
            (
                std::mem::take(&mut self.source_file_id),
                crate::crypto::random_file_id()?,
            )
        };
        crate::writer::serialize::serialize_writer_encrypted(
            &mut self.writer,
            self.catalog_num,
            self.info_num,
            &config,
            &permanent_id,
            &changing_id,
        )
    }

    /// Serialize with the source's `/Encrypt` dictionary and file key.
    fn build_with_source_encryption(mut self) -> Result<Vec<u8>> {
        let Some((mut state, Some(encrypt_dict))) = self.source_encryption.take() else {
            return Err(crate::error::JustPdfError::EncryptionError {
                detail: "the source /Encrypt dictionary could not be read".into(),
            });
        };
        let id_array = [
            PdfObject::String(state.file_id.clone()),
            PdfObject::String(crate::crypto::random_file_id()?),
        ];
        let encrypt_ref = self.writer.add_object(PdfObject::Dict(encrypt_dict));
        state.encrypt_obj_num = Some(encrypt_ref.obj_num);
        crate::writer::serialize::serialize_writer_with_state(
            &self.writer,
            self.catalog_num,
            self.info_num,
            &encrypt_ref,
            &state,
            &id_array,
        )
    }

    /// Pack eligible objects at generation 0 into object streams (PDF 1.5+),
    /// at most `max_objects_per_stream` per stream, each container at a newly
    /// allocated object number. Returns the compressed-object entries for
    /// [`Self::build_with_xref_stream`], or an error, with the writer
    /// unchanged, when `max_objects_per_stream` is 0, and `AnnotationError` as
    /// `build` does. Apply redactions and edit
    /// pages before packing:
    /// [`apply_redactions`](crate::annot::redact::apply_redactions) and the page
    /// edits, such as [`delete_page`](Self::delete_page), refuse a packed
    /// modifier.
    pub fn pack_object_streams(
        &mut self,
        max_objects_per_stream: usize,
    ) -> Result<Vec<crate::writer::object_stream::CompressedObjInfo>> {
        self.prepare_output()?;
        let catalog_num = self.catalog_num;
        let pages_num = match self.find_object(catalog_num) {
            Some(PdfObject::Dict(catalog)) => catalog.get_ref(b"Pages").map(|r| r.obj_num),
            _ => None,
        };
        let writer = &self.writer;
        let packed = crate::writer::object_stream::pack_objects(
            &writer.objects,
            max_objects_per_stream,
            |obj_num, obj| {
                writer.generation(obj_num) == 0
                    && crate::writer::object_stream::is_eligible(
                        obj_num,
                        obj,
                        catalog_num,
                        pages_num,
                        None,
                    )
            },
            writer.next_obj_num,
        )?;
        self.writer.objects = packed.objects;
        if let Some(last) = packed.compressed.iter().map(|c| c.objstm_num).max() {
            self.writer.next_obj_num = last + 1;
        }
        Ok(packed.compressed)
    }

    /// Serialize to PDF bytes using xref streams (PDF 1.5+).
    /// `compressed` contains info about objects packed into object streams.
    /// Returns an error when `set_encryption` was called, or
    /// `preserve_encryption` on an encrypted source, and `SignedDocument` and
    /// `AnnotationError` as `build` does.
    pub fn build_with_xref_stream(
        mut self,
        compressed: &[crate::writer::object_stream::CompressedObjInfo],
    ) -> Result<Vec<u8>> {
        self.signed_rewrite
            .check(self.allows_invalidating_signatures)?;
        self.prepare_output()?;
        let encrypted = match self.encryption {
            Encryption::None => false,
            Encryption::New(_) => true,
            Encryption::Source => self.source_encryption.is_some(),
        };
        if encrypted {
            return Err(crate::error::JustPdfError::UnsupportedEncryption {
                detail: "encryption is not supported when writing xref streams".into(),
            });
        }
        crate::writer::serialize::serialize_writer_with_xref_stream(
            &self.writer,
            compressed,
            self.catalog_num,
            self.info_num,
        )
    }

    /// Save to file; writes nothing when `build` returns an error.
    pub fn save(self, path: &Path) -> Result<()> {
        let bytes = self.build()?;
        std::fs::write(path, bytes)?;
        Ok(())
    }

    // --- helpers ---

    fn page_tree(&mut self) -> Result<PageTree> {
        if self.has_packed_objects() {
            return Err(crate::error::JustPdfError::InvalidObject {
                offset: 0,
                detail: "pages must be edited before pack_object_streams".into(),
            });
        }
        self.page_uses.forget_all();
        PageTree::read(&self.writer, &self.find_pages_ref()?)
    }

    fn find_pages_ref(&self) -> Result<IndirectRef> {
        // Look up Catalog → /Pages
        if let Some(PdfObject::Dict(catalog)) = self.find_object(self.catalog_num)
            && let Some(PdfObject::Reference(r)) = catalog.get(b"Pages")
        {
            return Ok(r.clone());
        }
        // Fallback: guess object 2
        Ok(IndirectRef {
            obj_num: 2,
            gen_num: 0,
        })
    }

    fn find_object(&self, obj_num: u32) -> Option<&PdfObject> {
        self.writer
            .objects
            .iter()
            .find(|(n, _)| *n == obj_num)
            .map(|(_, o)| o)
    }
}

/// Every in-use object of `doc` as it resolves, except the trailer's
/// `/Encrypt` dictionary. `from_document` copies those that are `Ok`.
fn source_objects(
    doc: &PdfDocument,
) -> impl Iterator<Item = (IndirectRef, Result<PdfObject>)> + '_ {
    let encrypt_obj_num = doc.trailer().get_ref(b"Encrypt").map(|r| r.obj_num);
    doc.object_refs()
        .filter(move |r| Some(r.obj_num) != encrypt_obj_num)
        .map(|r| {
            let resolved = doc.resolve_held(&r);
            (r, resolved)
        })
}

/// The trailer's `/Encrypt` dictionary of `doc`, as written, when it can be
/// read.
fn source_encrypt_dict(doc: &PdfDocument) -> Option<PdfDict> {
    match doc.trailer().get(b"Encrypt")? {
        PdfObject::Dict(d) => Some(d.clone()),
        PdfObject::Reference(r) => match doc.resolve(r).ok()? {
            PdfObject::Dict(d) => Some(d),
            _ => None,
        },
        _ => None,
    }
}

fn object_stream_numbers(objects: &[(u32, PdfObject)]) -> impl Iterator<Item = u32> + '_ {
    objects.iter().filter_map(|(num, obj)| match obj {
        PdfObject::Stream { dict, .. } if dict.get_name(b"Type") == Some(b"ObjStm") => Some(*num),
        _ => None,
    })
}

fn annotations_of_other_pages(
    objects: Objects<'_>,
    pages: &IndirectRef,
    page: &IndirectRef,
) -> Result<PageAnnotations> {
    let mut shown = PageAnnotations::default();
    let mut lists = HashSet::new();
    objects.walk_pages(pages, |page_ref, _, step| {
        if let TreeStep::Page(dict) = step
            && page_ref != page
            && let Some(annots) = dict.get(b"Annots")
            && annots
                .as_reference()
                .is_none_or(|r| lists.insert(r.obj_num))
            && let Some(PdfObject::Array(entries)) = objects.resolved(annots)
        {
            shown.add_placed(objects, entries);
        }
        Ok(())
    })?;
    Ok(shown)
}

fn reachable_from(objects: &HashMap<u32, &PdfObject>, pending: Vec<u32>) -> HashSet<u32> {
    reached_from(pending, |num, pending| {
        if let Some(object) = objects.get(&num) {
            collect_references(object, pending);
        }
        true
    })
}

pub(super) fn reached_from(
    mut pending: Vec<u32>,
    mut enter: impl FnMut(u32, &mut Vec<u32>) -> bool,
) -> HashSet<u32> {
    let mut reached = HashSet::new();
    while let Some(num) = pending.pop() {
        if !reached.contains(&num) && enter(num, &mut pending) {
            reached.insert(num);
        }
    }
    reached
}

fn is_unshown_entry(dict: &PdfDict, key: &[u8]) -> bool {
    match key {
        b"Perms" => dict.get_name(b"Type") == Some(b"Catalog"),
        b"Obj" => dict.get_name(b"Type") == Some(b"OBJR"),
        b"Stm" | b"StmOwn" => dict.get_i64(b"MCID").is_some(),
        _ => false,
    }
}

/// Collect all indirect reference object numbers from a PdfObject recursively.
pub(super) fn collect_references(obj: &PdfObject, refs: &mut Vec<u32>) {
    each_reference(obj, true, &mut |num, _| refs.push(num));
}

fn each_reference(obj: &PdfObject, is_shown: bool, found: &mut impl FnMut(u32, bool)) {
    match obj {
        PdfObject::Reference(r) => found(r.obj_num, is_shown),
        PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => {
            for (key, val) in dict.iter() {
                let is_shown = is_shown && !is_unshown_entry(dict, key);
                each_reference(val, is_shown, found);
            }
        }
        PdfObject::Array(arr) => {
            for item in arr {
                each_reference(item, is_shown, found);
            }
        }
        _ => {}
    }
}

/// Perform an incremental save of `doc`: append the objects the modifier changed
/// or added, mark the ones it removed as free, and follow them with a new xref
/// table and a trailer whose `/Prev` points at the original xref.
///
/// `modifier` must have been created from `doc`. An object is changed when its
/// value differs from `doc`'s. A removed object is one `from_document` copied
/// that the modifier no longer holds, other than an object stream that still
/// holds an unchanged object or one that could not be read; its entry is
/// `0000000000 65535 f`. With nothing changed or removed, the original bytes
/// are returned unchanged. The trailer carries the original trailer's keys,
/// except `/XRefStm` and those of a cross-reference stream. When `doc` is
/// encrypted, the appended objects are encrypted with its file key, so `doc`
/// must be authenticated.
///
/// Returns `RedactionsApplied`, and writes nothing, when `apply_redactions`
/// applied a Redact annotation on `modifier`: the original bytes this save
/// keeps still hold what the redaction erased. Write such a document with a
/// full save, [`DocumentModifier::build`] or [`DocumentModifier::save`].
pub fn incremental_save(doc: &PdfDocument, mut modifier: DocumentModifier) -> Result<Vec<u8>> {
    use std::io::Write;

    if modifier.redactions_applied {
        return Err(crate::error::JustPdfError::RedactionsApplied);
    }

    modifier.write_fonts();

    if matches!(modifier.encryption, Encryption::New(_)) {
        return Err(crate::error::JustPdfError::UnsupportedEncryption {
            detail: "set_encryption applies to a full rewrite, not an incremental save".into(),
        });
    }

    let original_data = doc.raw_data();
    let old_startxref = crate::xref::find_startxref(original_data)?;
    let previous = crate::xref::load_xref(original_data)?;

    let security = match doc.security_state() {
        Some(state) if state.file_key.is_none() => {
            return Err(crate::error::JustPdfError::EncryptionError {
                detail: "incremental save of an encrypted document requires authentication".into(),
            });
        }
        other => other,
    };

    let current: HashMap<u32, &PdfObject> = modifier
        .writer
        .objects
        .iter()
        .map(|(num, obj)| (*num, obj))
        .collect();
    let mut unchanged: HashSet<u32> = HashSet::new();
    let mut unreadable: Vec<u32> = Vec::new();
    let mut removed: Vec<u32> = Vec::new();
    for (iref, resolved) in source_objects(doc) {
        let num = iref.obj_num;
        let Ok(source_obj) = resolved else {
            unreadable.push(num);
            continue;
        };
        match current.get(&num) {
            None => removed.push(num),
            Some(obj)
                if **obj == source_obj
                    && doc
                        .xref
                        .get(num)
                        .and_then(crate::xref::XrefEntry::defined_generation)
                        == Some(modifier.writer.generation(num)) =>
            {
                unchanged.insert(num);
            }
            Some(_) => {}
        }
    }
    let live_object_streams: HashSet<u32> = unchanged
        .iter()
        .chain(&unreadable)
        .filter_map(|num| match doc.xref.get(*num) {
            Some(crate::xref::XrefEntry::Compressed { obj_stream_num, .. }) => {
                Some(*obj_stream_num)
            }
            _ => None,
        })
        .collect();
    removed.retain(|num| !live_object_streams.contains(num));
    let changed: Vec<&(u32, PdfObject)> = modifier
        .writer
        .objects
        .iter()
        .filter(|(num, _)| !unchanged.contains(num))
        .collect();
    if changed.is_empty() && removed.is_empty() {
        return Ok(original_data.to_vec());
    }

    let mut buf = original_data.to_vec();
    if !buf.ends_with(b"\n") {
        buf.push(b'\n');
    }

    let metadata_num = crate::writer::serialize::document_metadata_num(
        &modifier.writer.objects,
        modifier.catalog_ref().obj_num,
    );
    let mut offsets: Vec<(u32, usize)> = Vec::new();
    for (obj_num, obj) in changed {
        let gen_num = modifier.writer.generation(*obj_num);
        let write_obj = match security {
            Some(state) => crate::crypto::encrypt_object_for_writing(
                obj,
                state,
                *obj_num,
                gen_num,
                Some(*obj_num) == metadata_num,
            )?,
            None => obj.clone(),
        };
        offsets.push((*obj_num, buf.len()));
        writeln!(buf, "{} {} obj", obj_num, gen_num)?;
        crate::writer::serialize::serialize_object(&mut buf, &write_obj)?;
        write!(buf, "\nendobj\n")?;
    }

    let new_xref_offset = buf.len();
    writeln!(buf, "xref")?;
    let mut entries: Vec<(u32, Option<usize>)> = offsets
        .into_iter()
        .map(|(n, offset)| (n, Some(offset)))
        .chain(removed.into_iter().map(|n| (n, None)))
        .collect();
    entries.sort_by_key(|(n, _)| *n);
    for (obj_num, offset) in &entries {
        writeln!(buf, "{} 1", obj_num)?;
        match offset {
            Some(offset) => writeln!(
                buf,
                "{:010} {:05} n ",
                offset - previous.origin,
                modifier.writer.generation(*obj_num)
            )?,
            None => writeln!(buf, "{:010} {:05} f ", 0, 65535)?,
        }
    }

    let max_obj_num = entries.last().map(|(n, _)| *n).unwrap_or(0);
    let trailer = incremental_trailer(
        &previous.trailer,
        max_obj_num + 1,
        &modifier.catalog_ref(),
        modifier
            .info_num
            .map(|n| modifier.writer.reference_to(n))
            .as_ref(),
        old_startxref,
    );
    writeln!(buf, "trailer")?;
    crate::writer::serialize::serialize_dict(&mut buf, &trailer)?;
    write!(
        buf,
        "\nstartxref\n{}\n%%EOF\n",
        new_xref_offset - previous.origin
    )?;

    Ok(buf)
}

/// The trailer of an incremental update section: every key of `previous` (the
/// trailer being updated) except the cross-reference-stream keys and
/// `/XRefStm`, with `/Size` raised to at least `size`, `/Root` and — when given —
/// `/Info` replaced, and `/Prev` set to `prev_offset`.
pub(crate) fn incremental_trailer(
    previous: &PdfDict,
    size: u32,
    root: &IndirectRef,
    info: Option<&IndirectRef>,
    prev_offset: usize,
) -> PdfDict {
    const NOT_CARRIED: &[&[u8]] = &[
        b"Prev",
        b"XRefStm",
        b"Type",
        b"W",
        b"Index",
        b"Filter",
        b"DecodeParms",
        b"Length",
        b"F",
        b"FFilter",
        b"FDecodeParms",
        b"DL",
    ];

    let mut trailer = PdfDict::new();
    for (key, value) in previous.iter() {
        if !NOT_CARRIED.contains(&key.as_slice()) {
            trailer.insert(key.clone(), value.clone());
        }
    }
    let previous_size = previous.get_i64(b"Size").unwrap_or(0);
    trailer.insert(
        b"Size".to_vec(),
        PdfObject::Integer(previous_size.max(i64::from(size))),
    );
    trailer.insert(b"Root".to_vec(), PdfObject::Reference(root.clone()));
    if let Some(info) = info {
        trailer.insert(b"Info".to_vec(), PdfObject::Reference(info.clone()));
    }
    trailer.insert(b"Prev".to_vec(), PdfObject::Integer(prev_offset as i64));
    trailer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::collect_pages;
    use crate::writer::document::DocumentBuilder;
    use crate::writer::merge::merge_documents;
    use crate::writer::page::PageBuilder;

    fn create_test_pdf(text: &str, num_pages: usize) -> Vec<u8> {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");

        for i in 0..num_pages {
            let mut page = PageBuilder::new(612.0, 792.0);
            page.begin_text();
            page.set_font(&font, 12.0);
            page.move_to(72.0, 720.0);
            page.show_text(&format!("{} - Page {}", text, i + 1));
            page.end_text();
            doc.add_page(page);
        }

        doc.build().unwrap()
    }

    #[test]
    fn test_modifier_roundtrip() {
        let bytes = create_test_pdf("Hello", 2);
        let doc = PdfDocument::from_bytes(bytes).unwrap();

        let modifier = DocumentModifier::from_document(&doc).unwrap();
        let new_bytes = modifier.build().unwrap();

        let reparsed = PdfDocument::from_bytes(new_bytes).unwrap();
        let pages = collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 2);
    }

    #[test]
    fn test_delete_page() {
        let bytes = create_test_pdf("Test", 3);
        let doc = PdfDocument::from_bytes(bytes).unwrap();

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.delete_page(1).unwrap(); // remove middle page

        let new_bytes = modifier.build().unwrap();
        let reparsed = PdfDocument::from_bytes(new_bytes).unwrap();
        let pages = collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 2);
    }

    #[test]
    fn test_reorder_pages() {
        let bytes = create_test_pdf("Reorder", 3);
        let doc = PdfDocument::from_bytes(bytes).unwrap();

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.reorder_pages(&[2, 0, 1]).unwrap(); // reverse-ish

        let new_bytes = modifier.build().unwrap();
        let reparsed = PdfDocument::from_bytes(new_bytes).unwrap();
        let pages = collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 3);
    }

    #[test]
    fn test_set_info() {
        let bytes = create_test_pdf("Info", 1);
        let doc = PdfDocument::from_bytes(bytes).unwrap();

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "New Title");
        modifier.set_info(b"Author", "New Author");

        let new_bytes = modifier.build().unwrap();
        let text = String::from_utf8_lossy(&new_bytes);
        assert!(text.contains("New Title"));
        assert!(text.contains("New Author"));
    }

    #[test]
    fn test_merge_documents() {
        let bytes1 = create_test_pdf("Doc1", 2);
        let bytes2 = create_test_pdf("Doc2", 3);

        let doc1 = PdfDocument::from_bytes(bytes1).unwrap();
        let doc2 = PdfDocument::from_bytes(bytes2).unwrap();

        let merged = merge_documents(&[&doc1, &doc2], false).unwrap();

        let reparsed = PdfDocument::from_bytes(merged).unwrap();
        let pages = collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 5); // 2 + 3
    }

    fn page_with_objects(entries: &str, objects: &[String]) -> PdfDocument {
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /MediaBox [0 0 9 9] {entries} >>"),
        ];
        bodies.extend_from_slice(objects);
        document_of(&bodies)
    }

    fn document_of(bodies: &[String]) -> PdfDocument {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1);
        for (i, body) in bodies.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let at = pdf.len();
        pdf.extend_from_slice(xref.as_bytes());
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n",
                bodies.len() + 1
            )
            .as_bytes(),
        );
        PdfDocument::from_bytes(pdf).unwrap()
    }

    #[test]
    fn merging_follows_a_long_chain_of_links() {
        let mut linked: Vec<String> = (0..1_199)
            .map(|i| format!("<< /Number {i} /Next {} 0 R >>", 5 + i))
            .collect();
        linked.push("<< /Number 1199 >>".to_string());
        let doc = page_with_objects("/Annots [<< /Next 4 0 R >>]", &linked);

        let merged = PdfDocument::from_bytes(merge_documents(&[&doc], false).unwrap()).unwrap();
        assert_all_objects_resolve(&merged);

        let page = merged
            .resolve(&collect_pages(&merged).unwrap()[0].page_ref)
            .unwrap();
        let mut linking = page.as_dict().unwrap().get_array(b"Annots").unwrap()[0].clone();
        for i in 0..1_200 {
            let next = linking.as_dict().unwrap().get_ref(b"Next").unwrap().clone();
            linking = merged.resolve(&next).unwrap();
            assert_eq!(linking.as_dict().unwrap().get_i64(b"Number"), Some(i));
        }
    }

    #[test]
    fn merging_copies_a_shared_object_once_and_ends_at_a_cycle() {
        let doc = page_with_objects(
            "/Annots [4 0 R 5 0 R 6 0 R]",
            &[
                "<< /Number 4 /Other 5 0 R /Shared 6 0 R >>".to_string(),
                "<< /Number 5 /Other 4 0 R /Shared 6 0 R >>".to_string(),
                "<< /Length 1 /Number 6 >>\nstream\nx\nendstream".to_string(),
            ],
        );
        let merged = PdfDocument::from_bytes(merge_documents(&[&doc], false).unwrap()).unwrap();
        assert_all_objects_resolve(&merged);
        assert_eq!(merged.object_refs().count(), 6);

        let read = |object: &PdfObject| merged.resolve(object.as_reference().unwrap()).unwrap();
        let page = merged
            .resolve(&collect_pages(&merged).unwrap()[0].page_ref)
            .unwrap();
        let named = page.as_dict().unwrap().get_array(b"Annots").unwrap();
        let four = read(&named[0]);
        let five = read(&named[1]);
        for (dict, number, other) in [(&four, 4, &named[1]), (&five, 5, &named[0])] {
            let dict = dict.as_dict().unwrap();
            assert_eq!(dict.get_i64(b"Number"), Some(number));
            assert_eq!(dict.get(b"Other"), Some(other));
            assert_eq!(dict.get(b"Shared"), Some(&named[2]));
        }
        assert!(matches!(
            read(&named[2]),
            PdfObject::Stream { data, .. } if data == b"x"
        ));
    }

    #[test]
    fn merging_keeps_a_reference_with_the_wrong_generation_null() {
        let text = "BT /F1 9 Tf (Ghost) Tj ET";
        let objects = [
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
        ];
        let shown = ["5 5 R 5 0 R", "5 0 R 5 5 R", "5 5 R"].map(|contents| {
            let doc = page_with_objects(
                &format!("/Resources << /Font << /F1 4 0 R >> >> /Contents [{contents}]"),
                &objects,
            );
            let merged = PdfDocument::from_bytes(merge_documents(&[&doc], false).unwrap()).unwrap();
            [&doc, &merged].map(|doc| first_page_text(doc).trim().to_string())
        });

        assert_eq!(shown, [["Ghost"; 2], ["Ghost"; 2], [""; 2]]);
    }

    /// Text of the first page of `doc`.
    fn first_page_text(doc: &PdfDocument) -> String {
        let pages = collect_pages(doc).unwrap();
        crate::text::extract_page_text_string(doc, &pages[0]).unwrap()
    }

    /// Assert that every object listed in `doc`'s xref resolves.
    fn assert_all_objects_resolve(doc: &PdfDocument) {
        for r in doc.object_refs().collect::<Vec<_>>() {
            if let Err(e) = doc.resolve(&r) {
                panic!("object {} {} does not resolve: {e}", r.obj_num, r.gen_num);
            }
        }
    }

    /// A one-page PDF reading "Secret page", encrypted with user password
    /// `user` and owner password `owner`.
    fn create_encrypted_pdf(method: crate::crypto::EncryptionMethod) -> Vec<u8> {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let mut page = PageBuilder::new(612.0, 792.0);
        page.begin_text();
        page.set_font(&font, 12.0);
        page.move_to(72.0, 720.0);
        page.show_text("Secret page");
        page.end_text();
        doc.add_page(page);
        doc.set_encryption(crate::crypto::EncryptionConfig {
            user_password: b"user".to_vec(),
            owner_password: b"owner".to_vec(),
            permissions: crate::crypto::Permissions::allow_all(),
            method,
            encrypt_metadata: true,
        });
        doc.build().unwrap()
    }

    #[test]
    fn test_incremental_save_keeps_encryption() {
        use crate::crypto::EncryptionMethod;
        for method in [
            EncryptionMethod::RC4_128,
            EncryptionMethod::AES128,
            EncryptionMethod::AES256,
        ] {
            let original = create_encrypted_pdf(method);
            let mut doc = PdfDocument::from_bytes(original.clone()).unwrap();
            doc.authenticate(b"user").unwrap();
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.set_info(b"Title", "Updated Title");

            let result = incremental_save(&doc, modifier).unwrap();
            assert_eq!(&result[..original.len()], &original[..]);
            let appended = &result[original.len()..];
            assert!(
                !appended.windows(13).any(|w| w == b"Updated Title"),
                "{method:?}: appended objects are plaintext"
            );

            let mut reopened = PdfDocument::from_bytes(result).unwrap();
            assert!(reopened.is_encrypted(), "{method:?}");
            assert!(!reopened.is_authenticated(), "{method:?}");
            assert_eq!(
                reopened.trailer().get(b"Encrypt"),
                doc.trailer().get(b"Encrypt")
            );
            assert!(doc.trailer().get(b"ID").is_some());
            assert_eq!(reopened.trailer().get(b"ID"), doc.trailer().get(b"ID"));
            assert!(reopened.authenticate(b"wrong").is_err(), "{method:?}");
            reopened.authenticate(b"user").unwrap();

            assert_all_objects_resolve(&reopened);
            assert_eq!(
                first_page_text(&reopened).trim(),
                "Secret page",
                "{method:?}"
            );
            let info = match reopened.trailer().get(b"Info") {
                Some(PdfObject::Reference(r)) => r.clone(),
                other => panic!("{method:?}: unexpected /Info {other:?}"),
            };
            let title = match reopened.resolve(&info).unwrap() {
                PdfObject::Dict(d) => d.get(b"Title").cloned(),
                other => panic!("{method:?}: unexpected Info {other:?}"),
            };
            assert_eq!(
                title,
                Some(PdfObject::String(b"Updated Title".to_vec())),
                "{method:?}"
            );
        }
    }

    #[test]
    fn test_from_document_requires_authentication() {
        let original = create_encrypted_pdf(crate::crypto::EncryptionMethod::AES128);
        let doc = PdfDocument::from_bytes(original).unwrap();
        assert!(!doc.is_authenticated());
        assert!(matches!(
            DocumentModifier::from_document(&doc),
            Err(crate::error::JustPdfError::EncryptedDocument)
        ));
    }

    #[test]
    fn test_incremental_save_reopens_with_intact_objects() {
        let original = create_test_pdf("Original", 2);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();
        assert_all_objects_resolve(&reopened);
        assert!(first_page_text(&reopened).contains("Original"));
    }

    /// Byte offset of object `obj_num` in `doc`, when it is an uncompressed in-use entry.
    fn object_offset(doc: &PdfDocument, obj_num: u32) -> Option<usize> {
        match doc.xref.get(obj_num) {
            Some(crate::xref::XrefEntry::InUse { offset, .. }) => Some(*offset as usize),
            _ => None,
        }
    }

    #[test]
    fn test_incremental_save_appends_only_changed_objects() {
        let original = create_test_pdf("Original", 2);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let source_nums: Vec<u32> = doc.object_refs().map(|r| r.obj_num).collect();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");
        let info_num = modifier.info_num.unwrap();

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        assert!(object_offset(&reopened, info_num).unwrap() >= original.len());
        let rewritten: Vec<u32> = source_nums
            .iter()
            .copied()
            .filter(|&n| n != info_num)
            .filter(|&n| object_offset(&reopened, n).unwrap() >= original.len())
            .collect();
        assert!(
            rewritten.is_empty(),
            "unchanged objects appended: {rewritten:?}"
        );
        assert!(source_nums.len() > 3);
        assert_all_objects_resolve(&reopened);
        assert!(first_page_text(&reopened).contains("Original"));
    }

    #[test]
    fn test_incremental_save_without_changes_returns_the_original() {
        let original = create_test_pdf("Original", 1);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let modifier = DocumentModifier::from_document(&doc).unwrap();

        assert_eq!(incremental_save(&doc, modifier).unwrap(), original);
    }

    #[test]
    fn test_incremental_save_frees_removed_objects() {
        let original = create_test_pdf("Original", 2);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let second_page = collect_pages(&doc).unwrap()[1].page_ref.clone();
        let second_contents = match doc.resolve(&second_page).unwrap() {
            PdfObject::Dict(d) => d.get_ref(b"Contents").unwrap().obj_num,
            other => panic!("unexpected page {other:?}"),
        };
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.delete_page(1).unwrap();
        modifier.garbage_collect();

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        for num in [second_page.obj_num, second_contents] {
            match reopened.xref.get(num) {
                Some(crate::xref::XrefEntry::Free {
                    next_free: 0,
                    gen_num: 65535,
                }) => {}
                other => panic!("object {num}: expected a free entry, got {other:?}"),
            }
        }
        let pages = collect_pages(&reopened).unwrap();
        assert_eq!(pages.len(), 1);
        assert!(object_offset(&reopened, pages[0].page_ref.obj_num).unwrap() < original.len());
        assert_all_objects_resolve(&reopened);
        assert!(first_page_text(&reopened).contains("Page 1"));
    }

    /// `data` with an update section whose xref lists object `obj_num` at
    /// generation `gen_num` and at bytes that are not an object.
    fn append_unresolvable_object(data: &[u8], obj_num: u32, gen_num: u16) -> Vec<u8> {
        append_object_bytes(data, obj_num, gen_num, b"garbage")
    }

    fn append_object_bytes(data: &[u8], obj_num: u32, gen_num: u16, bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let doc = PdfDocument::from_bytes(data.to_vec()).unwrap();
        let mut buf = data.to_vec();
        let object_offset = buf.len();
        buf.extend_from_slice(bytes);
        buf.push(b'\n');
        let xref_offset = buf.len();
        write!(
            buf,
            "xref\n{obj_num} 1\n{object_offset:010} {gen_num:05} n \r\ntrailer\n"
        )
        .unwrap();
        let trailer = incremental_trailer(
            doc.trailer(),
            obj_num + 1,
            doc.catalog_ref().unwrap(),
            None,
            crate::xref::find_startxref(data).unwrap(),
        );
        crate::writer::serialize::serialize_dict(&mut buf, &trailer).unwrap();
        write!(buf, "\nstartxref\n{xref_offset}\n%%EOF\n").unwrap();
        buf
    }

    #[test]
    fn test_incremental_save_keeps_an_object_that_does_not_resolve() {
        let plain = create_test_pdf("Original", 1);
        let broken_num = PdfDocument::from_bytes(plain.clone())
            .unwrap()
            .object_refs()
            .map(|r| r.obj_num)
            .max()
            .unwrap()
            + 1;
        let original = append_unresolvable_object(&plain, broken_num, 0);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        assert!(object_offset(&doc, broken_num).is_some());
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        assert_eq!(
            object_offset(&reopened, broken_num),
            object_offset(&doc, broken_num)
        );
        assert!(first_page_text(&reopened).contains("Original"));
    }

    #[test]
    fn test_from_document_lists_the_objects_it_could_not_read_by_number() {
        let broken: Vec<(u32, u16)> = (0..8).map(|i| (100 + i, i as u16)).collect();
        let original = broken.iter().fold(
            create_test_pdf("Original", 1),
            |data, &(num, generation)| append_unresolvable_object(&data, num, generation),
        );
        let doc = PdfDocument::from_bytes(original).unwrap();

        let modifier = DocumentModifier::from_document(&doc).unwrap();

        let listed: Vec<(u32, u16)> = modifier
            .unreadable_objects()
            .iter()
            .map(|o| (o.obj_num, o.gen_num))
            .collect();
        assert_eq!(listed, broken);
        for object in modifier.unreadable_objects() {
            let iref = IndirectRef {
                obj_num: object.obj_num,
                gen_num: object.gen_num,
            };
            assert_eq!(doc.resolve(&iref).unwrap(), PdfObject::Null);
            assert_eq!(
                object.error,
                format!("object not found: {} {} R", iref.obj_num, iref.gen_num)
            );
            assert!(modifier.find_object_pub(object.obj_num).is_none());
        }
    }

    #[test]
    fn test_an_unused_number_at_offset_0_is_not_listed_as_unreadable() {
        let objects = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
                       2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n";
        let mut data = format!("%PDF-1.7\n{objects}");
        let xref = data.len();
        let second = data.find("2 0 obj").unwrap();
        data.push_str(&format!(
            "xref\n0 4\n0000000000 65535 f \n{:010} 00000 n \n{second:010} 00000 n \n\
             0000000000 00000 n \ntrailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            9
        ));
        let doc = PdfDocument::from_bytes(data.into_bytes()).unwrap();
        let modifier = DocumentModifier::from_document(&doc).unwrap();
        assert!(modifier.unreadable_objects().is_empty());
        assert!(modifier.find_object_pub(2).is_some());
    }

    #[test]
    fn test_an_object_missing_from_the_file_is_not_copied_as_null() {
        let source = PdfDocument::from_bytes(create_test_pdf("Original", 1)).unwrap();
        let page_num = collect_pages(&source).unwrap()[0].page_ref.obj_num;
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        let mut page = modifier
            .find_object(page_num)
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        page.insert(
            b"Annots".to_vec(),
            PdfObject::Reference(IndirectRef {
                obj_num: 100,
                gen_num: 0,
            }),
        );
        modifier.set_object(page_num, PdfObject::Dict(page));
        let data = append_unresolvable_object(&modifier.build().unwrap(), 100, 0);
        let doc = PdfDocument::from_bytes(data).unwrap();

        let merging = merge_documents(&[&doc], false).unwrap_err();
        assert!(matches!(
            merging,
            crate::error::JustPdfError::MergeInput { index: 0, source }
                if matches!(*source, crate::error::JustPdfError::ObjectNotFound { obj_num: 100, .. })
        ));
        let linearized = crate::writer::linearize::linearize(&doc, false).unwrap();
        assert!(!linearized.windows(9).any(|w| w == b"100 0 obj"));
    }

    #[test]
    fn test_from_document_lists_short_printable_errors() {
        let long = "k".repeat(10_000);
        let bodies = [
            format!("<< ({long}) 1 >>"),
            format!("\u{1b}c\u{9b}31m{long}"),
            format!("+-{}", "1".repeat(10_000)),
            format!("+-.{}", "1".repeat(10_000)),
        ];
        let mut data = create_test_pdf("Original", 1);
        for (num, body) in (100..).zip(&bodies) {
            data = append_object_bytes(&data, num, 0, format!("{num} 0 obj\n{body}").as_bytes());
        }
        let doc = PdfDocument::from_bytes(data).unwrap();

        let modifier = DocumentModifier::from_document(&doc).unwrap();

        assert_eq!(modifier.unreadable_objects().len(), bodies.len());
        for UnreadableObject { obj_num, error, .. } in modifier.unreadable_objects() {
            assert!(error.len() < 200, "{obj_num}: {} bytes", error.len());
            assert!(!error.contains(char::is_control), "{obj_num}: {error:?}");
        }
    }

    #[test]
    fn test_from_document_lists_nothing_for_a_document_it_reads_whole() {
        let plain = PdfDocument::from_bytes(create_test_pdf("Original", 1)).unwrap();
        for doc in [plain, authenticated_aes128_source()] {
            let modifier = DocumentModifier::from_document(&doc).unwrap();
            assert_eq!(modifier.unreadable_objects(), []);
        }
    }

    /// A two-page PDF whose eligible objects are packed into object streams,
    /// written with an xref stream.
    fn create_packed_pdf() -> Vec<u8> {
        let doc = PdfDocument::from_bytes(create_test_pdf("Packed", 2)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let catalog_num = modifier.catalog_num;
        let pages_num = modifier.find_pages_ref().unwrap().obj_num;
        let packed = crate::writer::object_stream::pack_object_streams(
            &modifier.writer.objects,
            100,
            catalog_num,
            Some(pages_num),
            None,
        )
        .unwrap();
        assert!(!packed.compressed.is_empty());
        modifier.writer.objects = packed.objects;
        modifier.build_with_xref_stream(&packed.compressed).unwrap()
    }

    #[test]
    fn test_incremental_save_keeps_object_streams_that_hold_unchanged_objects() {
        let original = create_packed_pdf();
        let doc = PdfDocument::from_bytes(original).unwrap();
        let containers: Vec<u32> = doc
            .object_refs()
            .filter_map(|r| match doc.xref.get(r.obj_num) {
                Some(crate::xref::XrefEntry::Compressed { obj_stream_num, .. }) => {
                    Some(*obj_stream_num)
                }
                _ => None,
            })
            .collect();
        assert!(!containers.is_empty());
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");
        modifier.garbage_collect();

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        for num in containers {
            assert!(
                !matches!(
                    reopened.xref.get(num),
                    Some(crate::xref::XrefEntry::Free { .. })
                ),
                "object stream {num} freed"
            );
        }
        assert_all_objects_resolve(&reopened);
        assert_eq!(collect_pages(&reopened).unwrap().len(), 2);
        assert!(first_page_text(&reopened).contains("Packed"));
    }

    #[test]
    fn test_incremental_save_keeps_the_object_stream_of_an_unreadable_object() {
        let mut original = create_packed_pdf();
        let healthy = PdfDocument::from_bytes(original.clone()).unwrap();
        let packed: Vec<(IndirectRef, u32)> = healthy
            .object_refs()
            .filter_map(|r| match healthy.xref.get(r.obj_num) {
                Some(crate::xref::XrefEntry::Compressed { obj_stream_num, .. }) => {
                    let container = *obj_stream_num;
                    Some((r, container))
                }
                _ => None,
            })
            .collect();
        for container in packed.iter().map(|(_, c)| *c).collect::<HashSet<_>>() {
            let iref = IndirectRef {
                obj_num: container,
                gen_num: 0,
            };
            let PdfObject::Stream { data, .. } = healthy.resolve(&iref).unwrap() else {
                panic!("object {container} is not a stream");
            };
            let at = original
                .windows(data.len())
                .position(|w| w == data)
                .unwrap();
            original[at..at + data.len()].fill(0xff);
        }
        let doc = PdfDocument::from_bytes(original).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        assert!(!packed.is_empty());
        assert_eq!(modifier.unreadable_objects().len(), packed.len());
        modifier.set_info(b"Title", "Updated Title");
        modifier.garbage_collect();

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        for (iref, container) in packed {
            assert_eq!(
                object_offset(&reopened, container),
                object_offset(&doc, container)
            );
            assert_eq!(
                reopened.resolve(&iref).unwrap_err().to_string(),
                doc.resolve(&iref).unwrap_err().to_string()
            );
        }
    }

    #[test]
    fn test_incremental_save_deletes_a_page_of_a_packed_document() {
        let original = create_packed_pdf();
        let doc = PdfDocument::from_bytes(original).unwrap();
        let second_page = collect_pages(&doc).unwrap()[1].page_ref.obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.delete_page(1).unwrap();
        modifier.garbage_collect();

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        assert!(matches!(
            reopened.xref.get(second_page),
            Some(crate::xref::XrefEntry::Free { .. })
        ));
        assert_all_objects_resolve(&reopened);
        assert_eq!(collect_pages(&reopened).unwrap().len(), 1);
        assert!(first_page_text(&reopened).contains("Packed - Page 1"));
    }

    #[test]
    fn test_incremental_save_of_an_encrypted_document() {
        let original = create_test_pdf("Secret", 2);
        let original = encrypt_with_modifier(original, crate::crypto::EncryptionMethod::AES128);
        let mut doc = PdfDocument::from_bytes(original.clone()).unwrap();
        doc.authenticate(b"user").unwrap();
        let encrypt_num = doc.trailer().get_ref(b"Encrypt").unwrap().obj_num;

        let unchanged = DocumentModifier::from_document(&doc).unwrap();
        assert_eq!(incremental_save(&doc, unchanged).unwrap(), original);

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.delete_page(1).unwrap();
        modifier.garbage_collect();
        let result = incremental_save(&doc, modifier).unwrap();
        let mut reopened = PdfDocument::from_bytes(result).unwrap();

        assert!(matches!(
            reopened.xref.get(encrypt_num),
            Some(crate::xref::XrefEntry::InUse { .. })
        ));
        reopened.authenticate(b"user").unwrap();
        assert_all_objects_resolve(&reopened);
        assert_eq!(collect_pages(&reopened).unwrap().len(), 1);
        assert!(first_page_text(&reopened).contains("Secret - Page 1"));
    }

    #[test]
    fn test_incremental_save_appends_an_object_edited_in_place() {
        let original = create_test_pdf("Original", 1);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let page_num = collect_pages(&doc).unwrap()[0].page_ref.obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        for (num, obj) in modifier.writer().objects.iter_mut() {
            if let (true, PdfObject::Dict(page)) = (*num == page_num, obj) {
                page.insert(b"Rotate".to_vec(), PdfObject::Integer(90));
            }
        }

        let result = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(result).unwrap();

        assert!(object_offset(&reopened, page_num).unwrap() >= original.len());
        let page = collect_pages(&reopened).unwrap()[0].page_ref.clone();
        match reopened.resolve(&page).unwrap() {
            PdfObject::Dict(d) => assert_eq!(d.get(b"Rotate"), Some(&PdfObject::Integer(90))),
            other => panic!("unexpected page {other:?}"),
        }
        assert_all_objects_resolve(&reopened);
    }

    #[test]
    fn test_incremental_save_after_xref_stream_section() {
        let doc = PdfDocument::from_bytes(create_test_pdf("Streamed", 1)).unwrap();
        let original = DocumentModifier::from_document(&doc)
            .unwrap()
            .build_with_xref_stream(&[])
            .unwrap();
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        assert_eq!(doc.trailer().get_name(b"Type"), Some(b"XRef".as_slice()));
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");

        let result = incremental_save(&doc, modifier).unwrap();
        assert!(result.len() > original.len());
        let reopened = PdfDocument::from_bytes(result).unwrap();
        for key in [
            &b"Type"[..],
            b"W",
            b"Index",
            b"Filter",
            b"DecodeParms",
            b"Length",
        ] {
            assert!(
                reopened.trailer().get(key).is_none(),
                "stream key /{} copied into the trailer",
                String::from_utf8_lossy(key)
            );
        }
        assert_all_objects_resolve(&reopened);
        assert!(first_page_text(&reopened).contains("Streamed"));
    }

    #[test]
    fn test_incremental_trailer_copies_previous_keys() {
        let mut previous = PdfDict::new();
        for (key, value) in [
            (&b"Size"[..], PdfObject::Integer(40)),
            (
                b"Root",
                PdfObject::Reference(IndirectRef {
                    obj_num: 1,
                    gen_num: 0,
                }),
            ),
            (
                b"Info",
                PdfObject::Reference(IndirectRef {
                    obj_num: 2,
                    gen_num: 0,
                }),
            ),
            (
                b"Encrypt",
                PdfObject::Reference(IndirectRef {
                    obj_num: 3,
                    gen_num: 0,
                }),
            ),
            (
                b"ID",
                PdfObject::Array(vec![
                    PdfObject::String(vec![1; 16]),
                    PdfObject::String(vec![2; 16]),
                ]),
            ),
            (b"Custom", PdfObject::Name(b"Kept".to_vec())),
            (b"Prev", PdfObject::Integer(9)),
            (b"XRefStm", PdfObject::Integer(99)),
            (b"Type", PdfObject::Name(b"XRef".to_vec())),
            (b"W", PdfObject::Array(vec![PdfObject::Integer(1)])),
            (b"Index", PdfObject::Array(vec![PdfObject::Integer(0)])),
            (b"Filter", PdfObject::Name(b"FlateDecode".to_vec())),
            (b"DecodeParms", PdfObject::Dict(PdfDict::new())),
            (b"Length", PdfObject::Integer(12)),
        ] {
            previous.insert(key.to_vec(), value);
        }
        let root = IndirectRef {
            obj_num: 7,
            gen_num: 0,
        };

        let trailer = incremental_trailer(&previous, 20, &root, None, 1234);
        assert_eq!(trailer.get(b"Size"), Some(&PdfObject::Integer(40)));
        assert_eq!(
            trailer.get(b"Root"),
            Some(&PdfObject::Reference(root.clone()))
        );
        assert_eq!(trailer.get(b"Prev"), Some(&PdfObject::Integer(1234)));
        for key in [&b"Info"[..], b"Encrypt", b"ID", b"Custom"] {
            assert_eq!(
                trailer.get(key),
                previous.get(key),
                "/{}",
                String::from_utf8_lossy(key)
            );
        }
        for key in [
            &b"XRefStm"[..],
            b"Type",
            b"W",
            b"Index",
            b"Filter",
            b"DecodeParms",
            b"Length",
        ] {
            assert!(
                trailer.get(key).is_none(),
                "/{}",
                String::from_utf8_lossy(key)
            );
        }

        let info = IndirectRef {
            obj_num: 8,
            gen_num: 0,
        };
        let trailer = incremental_trailer(&previous, 50, &root, Some(&info), 1234);
        assert_eq!(trailer.get(b"Size"), Some(&PdfObject::Integer(50)));
        assert_eq!(trailer.get(b"Info"), Some(&PdfObject::Reference(info)));
    }

    #[test]
    fn test_incremental_save() {
        let original = create_test_pdf("Original", 1);
        let original_len = original.len();

        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Updated Title");

        let result = incremental_save(&doc, modifier).unwrap();

        // The result should start with the original bytes
        assert!(result.len() > original_len);
        assert_eq!(&result[..original_len], &original[..]);

        // Should contain the new title
        let text = String::from_utf8_lossy(&result);
        assert!(text.contains("Updated Title"));

        // Should contain /Prev
        assert!(text.contains("/Prev"));

        // Should end with %%EOF
        let tail = String::from_utf8_lossy(&result[result.len().saturating_sub(50)..]);
        assert!(tail.contains("%%EOF"));
    }

    #[test]
    fn test_garbage_collect() {
        let bytes = create_test_pdf("GC Test", 1);
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "GC Test");
        let info_num = modifier.info_num.unwrap();

        // Run GC first to establish baseline (some objects from parsing may be unreachable)
        modifier.garbage_collect();
        assert!(modifier.find_object(info_num).is_some());
        let count_baseline = modifier.writer.objects.len();

        // Add unreachable (orphan) objects
        modifier.add_object(PdfObject::Integer(999));
        modifier.add_object(PdfObject::String(b"orphan".to_vec()));
        let count_with_orphans = modifier.writer.objects.len();
        assert_eq!(count_with_orphans, count_baseline + 2);

        // Run GC again
        modifier.garbage_collect();
        let count_after = modifier.writer.objects.len();

        // The orphan objects should be removed, back to baseline
        assert_eq!(count_after, count_baseline);
    }

    #[test]
    fn test_resource_conflict_merge() {
        // Create two docs that both use "F1" as font resource name.
        // The deep_copy approach assigns new object numbers, so each page
        // keeps its own independent Resources dict. No conflict occurs.
        let bytes1 = create_test_pdf("Doc1", 1);
        let bytes2 = create_test_pdf("Doc2", 1);

        let doc1 = PdfDocument::from_bytes(bytes1).unwrap();
        let doc2 = PdfDocument::from_bytes(bytes2).unwrap();

        let merged = merge_documents(&[&doc1, &doc2], false).unwrap();

        let reparsed = PdfDocument::from_bytes(merged).unwrap();
        let pages = collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 2);

        // Both pages should be independently valid (each has its own Resources)
        // Verify the merged PDF is parseable
        assert!(reparsed.catalog_ref().is_some());
    }

    /// A plain one-page PDF reading "Secret page" with `/Title (Plain title)`,
    /// and `/ID [<first> <second>]` in its trailer when `id` is given.
    fn create_plain_pdf(id: Option<(&[u8], &[u8])>) -> Vec<u8> {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let mut page = PageBuilder::new(612.0, 792.0);
        page.begin_text();
        page.set_font(&font, 12.0);
        page.move_to(72.0, 720.0);
        page.show_text("Secret page");
        page.end_text();
        doc.add_page(page);
        doc.set_title("Plain title");
        let bytes = doc.build().unwrap();
        let Some((first, second)) = id else {
            return bytes;
        };
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<String>();
        let at = bytes
            .windows(10)
            .rposition(|w| w == b"trailer\n<<")
            .unwrap()
            + 10;
        let mut out = bytes[..at].to_vec();
        out.extend_from_slice(format!(" /ID [<{}> <{}>]", hex(first), hex(second)).as_bytes());
        out.extend_from_slice(&bytes[at..]);
        out
    }

    fn encryption_config(
        method: crate::crypto::EncryptionMethod,
    ) -> crate::crypto::EncryptionConfig {
        crate::crypto::EncryptionConfig {
            user_password: b"user".to_vec(),
            owner_password: b"owner".to_vec(),
            permissions: crate::crypto::Permissions::allow_all(),
            method,
            encrypt_metadata: true,
        }
    }

    /// Encrypt `source` through `DocumentModifier::set_encryption` + `build`.
    fn encrypt_with_modifier(source: Vec<u8>, method: crate::crypto::EncryptionMethod) -> Vec<u8> {
        let doc = PdfDocument::from_bytes(source).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_encryption(encryption_config(method));
        modifier.build().unwrap()
    }

    fn trailer_id(doc: &PdfDocument) -> Vec<Vec<u8>> {
        match doc.trailer().get(b"ID") {
            Some(PdfObject::Array(arr)) => arr
                .iter()
                .map(|o| match o {
                    PdfObject::String(s) => s.clone(),
                    other => panic!("/ID element is not a string: {other:?}"),
                })
                .collect(),
            other => panic!("trailer /ID missing: {other:?}"),
        }
    }

    fn info_title(doc: &PdfDocument) -> Option<PdfObject> {
        let info = match doc.trailer().get(b"Info") {
            Some(PdfObject::Reference(r)) => r.clone(),
            other => panic!("unexpected /Info {other:?}"),
        };
        match doc.resolve(&info).unwrap() {
            PdfObject::Dict(d) => d.get(b"Title").cloned(),
            other => panic!("unexpected Info {other:?}"),
        }
    }

    #[test]
    fn an_aes128_file_without_a_top_level_length_opens_with_its_password() {
        use crate::crypto::EncryptionMethod;
        let bytes = encrypt_with_modifier(create_plain_pdf(None), EncryptionMethod::AES128);
        let top_level = b"/Filter /Standard /Length 128 ";
        let at = bytes
            .windows(top_level.len())
            .position(|w| w == top_level)
            .expect("the writer's /Encrypt dictionary layout");
        let mut stripped = bytes.clone();
        stripped[at + b"/Filter /Standard ".len()..at + top_level.len()].fill(b' ');
        assert!(!stripped.windows(top_level.len()).any(|w| w == top_level));

        let mut doc = PdfDocument::from_bytes(stripped).unwrap();
        doc.authenticate(b"user").unwrap();
        assert_eq!(first_page_text(&doc).trim(), "Secret page");
    }

    #[test]
    fn test_build_with_encryption_roundtrip() {
        use crate::crypto::EncryptionMethod;
        for method in [
            EncryptionMethod::RC4_128,
            EncryptionMethod::AES128,
            EncryptionMethod::AES256,
        ] {
            let bytes = encrypt_with_modifier(create_plain_pdf(None), method);
            assert!(
                !bytes.windows(11).any(|w| w == b"Plain title"),
                "{method:?}: /Info written in plaintext"
            );

            let mut doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
            assert!(doc.is_encrypted(), "{method:?}");
            assert!(!doc.is_authenticated(), "{method:?}");
            assert!(doc.authenticate(b"wrong").is_err(), "{method:?}");
            for password in [&b"user"[..], b"owner"] {
                let mut doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
                doc.authenticate(password).unwrap();
                assert_all_objects_resolve(&doc);
                assert_eq!(first_page_text(&doc).trim(), "Secret page", "{method:?}");
                assert_eq!(
                    info_title(&doc),
                    Some(PdfObject::String(b"Plain title".to_vec())),
                    "{method:?}"
                );
            }

            doc.authenticate(b"user").unwrap();
            let id = trailer_id(&doc);
            assert_eq!(id.len(), 2, "{method:?}");
            assert_eq!(id[0].len(), 16, "{method:?}");
            assert_eq!(
                id[0], id[1],
                "{method:?}: a file without /ID is written as new"
            );
        }
    }

    #[test]
    fn test_build_with_encryption_keeps_a_permanent_id_that_holds_a_carriage_return() {
        use crate::crypto::EncryptionMethod;
        let permanent = *b"AB\rCDEFGHIPQRSTU";
        for method in [EncryptionMethod::RC4_128, EncryptionMethod::AES128] {
            let bytes = encrypt_with_modifier(
                create_plain_pdf(Some((&permanent, b"changing-id-0002"))),
                method,
            );
            let mut doc = PdfDocument::from_bytes(bytes).unwrap();
            doc.authenticate(b"user").unwrap();

            assert_eq!(trailer_id(&doc)[0], permanent, "{method:?}");
            assert_eq!(first_page_text(&doc).trim(), "Secret page", "{method:?}");
        }
    }

    #[test]
    fn test_build_with_encryption_keeps_permanent_id_and_changes_the_other() {
        use crate::crypto::EncryptionMethod;
        let permanent = *b"permanent-id-001";
        let changing = *b"changing-id-0002";
        for method in [
            EncryptionMethod::RC4_128,
            EncryptionMethod::AES128,
            EncryptionMethod::AES256,
        ] {
            let bytes =
                encrypt_with_modifier(create_plain_pdf(Some((&permanent, &changing))), method);
            let mut doc = PdfDocument::from_bytes(bytes).unwrap();
            doc.authenticate(b"user").unwrap();
            assert_eq!(first_page_text(&doc).trim(), "Secret page", "{method:?}");

            let id = trailer_id(&doc);
            assert_eq!(id[0], permanent, "{method:?}");
            assert_eq!(id[1].len(), 16, "{method:?}");
            assert_ne!(
                id[1], permanent,
                "{method:?}: changing identifier not updated"
            );
            assert_ne!(
                id[1], changing,
                "{method:?}: changing identifier not updated"
            );
        }
    }

    #[test]
    fn test_build_with_encryption_treats_empty_id_as_absent() {
        let bytes = encrypt_with_modifier(
            create_plain_pdf(Some((b"", b""))),
            crate::crypto::EncryptionMethod::AES128,
        );
        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        doc.authenticate(b"user").unwrap();
        let id = trailer_id(&doc);
        assert_eq!(id[0].len(), 16);
        assert_eq!(id[0], id[1]);
    }

    #[test]
    fn test_build_without_encryption_decrypts_an_authenticated_source() {
        let original = create_encrypted_pdf(crate::crypto::EncryptionMethod::AES128);
        let mut doc = PdfDocument::from_bytes(original).unwrap();
        doc.authenticate(b"user").unwrap();
        let bytes = DocumentModifier::from_document(&doc)
            .unwrap()
            .build()
            .unwrap();

        let reopened = PdfDocument::from_bytes(bytes).unwrap();
        assert!(!reopened.is_encrypted());
        assert!(reopened.trailer().get(b"Encrypt").is_none());
        assert_eq!(first_page_text(&reopened).trim(), "Secret page");
    }

    #[test]
    fn test_build_with_xref_stream_refuses_encryption() {
        let doc = PdfDocument::from_bytes(create_plain_pdf(None)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_encryption(encryption_config(crate::crypto::EncryptionMethod::AES128));
        assert!(matches!(
            modifier.build_with_xref_stream(&[]),
            Err(crate::error::JustPdfError::UnsupportedEncryption { .. })
        ));
    }

    #[test]
    fn test_incremental_save_refuses_encryption() {
        let original = create_plain_pdf(None);
        let doc = PdfDocument::from_bytes(original.clone()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_encryption(encryption_config(crate::crypto::EncryptionMethod::AES128));
        assert!(matches!(
            incremental_save(&doc, modifier),
            Err(crate::error::JustPdfError::UnsupportedEncryption { .. })
        ));
    }

    #[test]
    fn test_build_with_encryption_reencrypts_an_authenticated_source() {
        use crate::crypto::EncryptionMethod;
        let original = create_encrypted_pdf(EncryptionMethod::AES128);
        let mut source = PdfDocument::from_bytes(original).unwrap();
        source.authenticate(b"user").unwrap();
        let source_id = trailer_id(&source);

        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        modifier.set_encryption(crate::crypto::EncryptionConfig {
            user_password: b"new-user".to_vec(),
            owner_password: b"new-owner".to_vec(),
            permissions: crate::crypto::Permissions::allow_all(),
            method: EncryptionMethod::AES256,
            encrypt_metadata: true,
        });
        let bytes = modifier.build().unwrap();

        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        assert!(
            doc.authenticate(b"user").is_err(),
            "old password still opens it"
        );
        doc.authenticate(b"new-user").unwrap();
        assert_eq!(first_page_text(&doc).trim(), "Secret page");
        let id = trailer_id(&doc);
        assert_eq!(id[0], source_id[0]);
        assert_ne!(id[1], source_id[1]);
    }

    #[test]
    fn test_build_with_encryption_encrypts_an_object_set_at_a_new_number() {
        let doc = PdfDocument::from_bytes(create_plain_pdf(None)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let next = modifier
            .writer()
            .objects
            .iter()
            .map(|(n, _)| *n)
            .max()
            .unwrap()
            + 1;
        modifier.set_object(next, PdfObject::String(b"TOPSECRET".to_vec()));
        modifier.set_encryption(encryption_config(crate::crypto::EncryptionMethod::AES128));
        let bytes = modifier.build().unwrap();
        assert!(
            !bytes.windows(9).any(|w| w == b"TOPSECRET"),
            "object written in plaintext"
        );

        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        doc.authenticate(b"user").unwrap();
        let secret = doc
            .resolve(&IndirectRef {
                obj_num: next,
                gen_num: 0,
            })
            .unwrap();
        assert_eq!(secret, PdfObject::String(b"TOPSECRET".to_vec()));
    }

    /// Occurrences of a standard security handler dictionary in `bytes`.
    fn count_standard_handlers(bytes: &[u8]) -> usize {
        bytes
            .windows(17)
            .filter(|w| w == b"/Filter /Standard")
            .count()
    }

    #[test]
    fn test_rewrite_drops_the_source_encrypt_dictionary() {
        use crate::crypto::EncryptionMethod;
        let original = create_encrypted_pdf(EncryptionMethod::AES128);
        assert_eq!(count_standard_handlers(&original), 1);
        let mut doc = PdfDocument::from_bytes(original).unwrap();
        doc.authenticate(b"user").unwrap();

        let plain = DocumentModifier::from_document(&doc)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(count_standard_handlers(&plain), 0, "old /Encrypt copied");

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_encryption(encryption_config(EncryptionMethod::AES256));
        let reencrypted = modifier.build().unwrap();
        assert_eq!(
            count_standard_handlers(&reencrypted),
            1,
            "old /Encrypt copied"
        );
    }

    /// `create_encrypted_pdf(AES128)` authenticated with `user`.
    fn authenticated_aes128_source() -> PdfDocument {
        let original = create_encrypted_pdf(crate::crypto::EncryptionMethod::AES128);
        let mut doc = PdfDocument::from_bytes(original).unwrap();
        doc.authenticate(b"user").unwrap();
        doc
    }

    #[test]
    fn test_preserve_encryption_on_an_unencrypted_source_writes_it_plain() {
        let doc = PdfDocument::from_bytes(create_plain_pdf(None)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.preserve_encryption();
        let reopened = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert!(!reopened.is_encrypted());
        assert_eq!(first_page_text(&reopened).trim(), "Secret page");
    }

    #[test]
    fn test_set_encryption_after_preserve_encryption_wins() {
        let source = authenticated_aes128_source();
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        modifier.preserve_encryption();
        modifier.set_encryption(crate::crypto::EncryptionConfig {
            user_password: b"new-user".to_vec(),
            owner_password: b"new-owner".to_vec(),
            permissions: crate::crypto::Permissions::allow_all(),
            method: crate::crypto::EncryptionMethod::AES256,
            encrypt_metadata: true,
        });
        let mut doc = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert!(doc.authenticate(b"user").is_err());
        doc.authenticate(b"new-user").unwrap();
        assert_eq!(first_page_text(&doc).trim(), "Secret page");
    }

    #[test]
    fn test_preserve_encryption_after_set_encryption_wins() {
        let source = authenticated_aes128_source();
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        modifier.set_encryption(encryption_config(crate::crypto::EncryptionMethod::AES256));
        modifier.preserve_encryption();
        let mut doc = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        assert!(!doc.is_authenticated());
        assert_eq!(doc.security_state().unwrap().encrypt_dict.r, 4);
        doc.authenticate(b"user").unwrap();
        assert_eq!(first_page_text(&doc).trim(), "Secret page");
    }

    #[test]
    fn test_preserve_encryption_encrypts_an_object_set_at_the_source_encrypt_number() {
        let source = authenticated_aes128_source();
        let encrypt_num = source.trailer().get_ref(b"Encrypt").unwrap().obj_num;
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        assert!(modifier.find_object_pub(encrypt_num).is_none());
        modifier.set_object(encrypt_num, PdfObject::String(b"TOPSECRET".to_vec()));
        modifier.preserve_encryption();
        let bytes = modifier.build().unwrap();
        assert!(
            !bytes.windows(9).any(|w| w == b"TOPSECRET"),
            "object written in plaintext"
        );

        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        doc.authenticate(b"user").unwrap();
        let secret = doc
            .resolve(&IndirectRef {
                obj_num: encrypt_num,
                gen_num: 0,
            })
            .unwrap();
        assert_eq!(secret, PdfObject::String(b"TOPSECRET".to_vec()));
    }

    #[test]
    fn test_build_with_xref_stream_refuses_preserved_encryption() {
        let source = authenticated_aes128_source();
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        modifier.preserve_encryption();
        assert!(matches!(
            modifier.build_with_xref_stream(&[]),
            Err(crate::error::JustPdfError::UnsupportedEncryption { .. })
        ));
    }

    #[test]
    fn test_incremental_save_accepts_preserved_encryption() {
        let source = authenticated_aes128_source();
        let mut modifier = DocumentModifier::from_document(&source).unwrap();
        modifier.set_info(b"Title", "Incremental title");
        modifier.preserve_encryption();
        let bytes = incremental_save(&source, modifier).unwrap();
        assert!(!bytes.windows(17).any(|w| w == b"Incremental title"));
        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        assert!(!doc.is_authenticated());
        doc.authenticate(b"user").unwrap();
        assert_eq!(
            info_title(&doc),
            Some(PdfObject::String(b"Incremental title".to_vec()))
        );
    }

    /// `source` with an update section that redefines its `/Info` dictionary at
    /// generation `gen_num` as `<< /Title (Generation one) >>`, the trailer's
    /// `/Info` reading `N gen_num R`. Encrypted with the source's file key when
    /// `password` is given.
    fn with_info_at_generation(source: Vec<u8>, password: Option<&[u8]>, gen_num: u16) -> Vec<u8> {
        use std::io::Write;
        let mut doc = PdfDocument::from_bytes(source.clone()).unwrap();
        if let Some(password) = password {
            doc.authenticate(password).unwrap();
        }
        let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let mut dict = PdfDict::new();
        dict.insert(
            b"Title".to_vec(),
            PdfObject::String(b"Generation one".to_vec()),
        );
        let info = match doc.security_state() {
            Some(state) => crate::crypto::encrypt_object_for_writing(
                &PdfObject::Dict(dict),
                state,
                info_num,
                gen_num,
                false,
            )
            .unwrap(),
            None => PdfObject::Dict(dict),
        };

        let mut buf = source.clone();
        let info_offset = buf.len();
        writeln!(buf, "{info_num} {gen_num} obj").unwrap();
        crate::writer::serialize::serialize_object(&mut buf, &info).unwrap();
        write!(buf, "\nendobj\n").unwrap();
        let xref_offset = buf.len();
        write!(
            buf,
            "xref\n{info_num} 1\n{info_offset:010} {gen_num:05} n \r\ntrailer\n"
        )
        .unwrap();
        let trailer = incremental_trailer(
            doc.trailer(),
            info_num + 1,
            doc.catalog_ref().unwrap(),
            Some(&IndirectRef {
                obj_num: info_num,
                gen_num,
            }),
            crate::xref::find_startxref(&source).unwrap(),
        );
        crate::writer::serialize::serialize_dict(&mut buf, &trailer).unwrap();
        write!(buf, "\nstartxref\n{xref_offset}\n%%EOF\n").unwrap();
        buf
    }

    #[test]
    fn test_a_reference_finds_an_object_at_its_own_generation_only() {
        let source = with_info_at_generation(create_plain_pdf(None), None, 1);
        let doc = PdfDocument::from_bytes(source).unwrap();
        let modifier = DocumentModifier::from_document(&doc).unwrap();
        let obj_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let found = [0, 1, 2]
            .map(|gen_num| modifier.find_referenced(&IndirectRef { obj_num, gen_num }))
            .map(|obj| obj.is_some());
        assert_eq!(found, [false, true, false]);
    }

    /// Assert that `bytes` keep the `/Info` of `with_info_at_generation` at
    /// generation `gen_num` — trailer reference, object header and xref entry —
    /// and that it reads `title` once opened with `password`.
    fn assert_info_at_generation(
        bytes: Vec<u8>,
        password: Option<&[u8]>,
        gen_num: u16,
        title: &[u8],
    ) {
        let mut doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
        if let Some(password) = password {
            doc.authenticate(password).unwrap();
        }
        let info = doc.trailer().get_ref(b"Info").unwrap().clone();
        assert_eq!(info.gen_num, gen_num, "trailer /Info");
        let header = format!("\n{} {gen_num} obj", info.obj_num);
        assert!(
            bytes.windows(header.len()).any(|w| w == header.as_bytes()),
            "no `{} {gen_num} obj` header",
            info.obj_num
        );
        assert!(
            matches!(
                doc.xref.get(info.obj_num),
                Some(crate::xref::XrefEntry::InUse { gen_num: g, .. }) if *g == gen_num
            ),
            "xref entry {:?}",
            doc.xref.get(info.obj_num)
        );
        assert_all_objects_resolve(&doc);
        assert_eq!(info_title(&doc), Some(PdfObject::String(title.to_vec())));
    }

    /// `create_plain_pdf` with its `/Info` at generation 1, plain or encrypted
    /// with user password `user`.
    fn generation_one_sources() -> Vec<(Vec<u8>, Option<&'static [u8]>)> {
        use crate::crypto::EncryptionMethod;
        let mut sources = vec![(
            with_info_at_generation(create_plain_pdf(None), None, 1),
            None,
        )];
        for method in [EncryptionMethod::RC4_128, EncryptionMethod::AES128] {
            let encrypted = encrypt_with_modifier(create_plain_pdf(None), method);
            let user: &'static [u8] = b"user";
            sources.push((
                with_info_at_generation(encrypted, Some(user), 1),
                Some(user),
            ));
        }
        sources
    }

    fn open(bytes: Vec<u8>, password: Option<&[u8]>) -> PdfDocument {
        let mut doc = PdfDocument::from_bytes(bytes).unwrap();
        if let Some(password) = password {
            doc.authenticate(password).unwrap();
        }
        doc
    }

    #[test]
    fn test_generation_one_source_reads_its_info() {
        for (source, password) in generation_one_sources() {
            assert_info_at_generation(source, password, 1, b"Generation one");
        }
    }

    #[test]
    fn test_build_keeps_a_source_generation() {
        for (source, password) in generation_one_sources() {
            let doc = open(source, password);
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.preserve_encryption();
            assert_info_at_generation(modifier.build().unwrap(), password, 1, b"Generation one");
        }
    }

    #[test]
    fn test_build_keeps_the_generation_of_a_replaced_object() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Replaced");
        assert_info_at_generation(modifier.build().unwrap(), None, 1, b"Replaced");
    }

    #[test]
    fn test_build_with_encryption_keeps_a_source_generation() {
        use crate::crypto::EncryptionMethod;
        for method in [EncryptionMethod::RC4_128, EncryptionMethod::AES128] {
            let (source, _) = generation_one_sources().remove(0);
            let doc = open(source, None);
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.set_encryption(encryption_config(method));
            assert_info_at_generation(
                modifier.build().unwrap(),
                Some(b"user"),
                1,
                b"Generation one",
            );
        }
    }

    #[test]
    fn test_build_with_xref_stream_keeps_a_source_generation() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let modifier = DocumentModifier::from_document(&doc).unwrap();
        assert_info_at_generation(
            modifier.build_with_xref_stream(&[]).unwrap(),
            None,
            1,
            b"Generation one",
        );
    }

    #[test]
    fn test_pack_object_streams_leaves_a_source_generation_unpacked() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let compressed = modifier.pack_object_streams(100).unwrap();
        assert!(!compressed.is_empty());
        assert!(compressed.iter().all(|c| c.obj_num != info_num));
        assert_info_at_generation(
            modifier.build_with_xref_stream(&compressed).unwrap(),
            None,
            1,
            b"Generation one",
        );
    }

    #[test]
    fn test_pack_object_streams_numbers_containers_above_every_source_number() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let max_source_num = doc.object_refs().map(|r| r.obj_num).max().unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier
            .writer
            .objects
            .retain(|(n, _)| *n != max_source_num);
        let compressed = modifier.pack_object_streams(100).unwrap();
        assert!(!compressed.is_empty());
        for c in &compressed {
            assert!(c.objstm_num > max_source_num, "{c:?}");
        }
        let next = modifier.writer.add_object(PdfObject::Null).obj_num;
        assert!(compressed.iter().all(|c| c.objstm_num < next), "{next}");
    }

    #[test]
    fn test_pack_object_streams_refuses_zero_objects_per_stream_and_keeps_the_writer() {
        let doc = PdfDocument::from_bytes(create_test_pdf("Zero", 2)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let objects = modifier.writer.objects.clone();
        let next_obj_num = modifier.writer.next_obj_num;
        assert!(matches!(
            modifier.pack_object_streams(0),
            Err(crate::error::JustPdfError::InvalidObject { .. })
        ));
        assert_eq!(modifier.writer.objects, objects);
        assert_eq!(modifier.writer.next_obj_num, next_obj_num);
    }

    #[test]
    fn test_build_with_xref_stream_refuses_a_compressed_object_at_a_source_generation() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let packed = crate::writer::object_stream::pack_object_streams(
            &modifier.writer.objects,
            100,
            modifier.catalog_num,
            Some(modifier.find_pages_ref().unwrap().obj_num),
            None,
        )
        .unwrap();
        assert!(packed.compressed.iter().any(|c| c.obj_num == info_num));
        modifier.writer.objects = packed.objects;
        assert!(matches!(
            modifier.build_with_xref_stream(&packed.compressed),
            Err(crate::error::JustPdfError::InvalidObject { .. })
        ));
    }

    #[test]
    fn test_build_with_xref_stream_refuses_an_object_stream_at_a_source_generation() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let packed = crate::writer::object_stream::pack_object_streams(
            &[(1, PdfObject::Integer(7))],
            100,
            0,
            None,
            None,
        )
        .unwrap();
        let container = packed.objects.into_iter().next().unwrap().1;
        for (num, obj) in modifier.writer.objects.iter_mut() {
            if *num == info_num {
                *obj = container.clone();
            }
        }
        let compressed = [crate::writer::object_stream::CompressedObjInfo {
            obj_num: modifier.writer.next_obj_num,
            objstm_num: info_num,
            index: 0,
        }];
        assert!(matches!(
            modifier.build_with_xref_stream(&compressed),
            Err(crate::error::JustPdfError::InvalidObject { .. })
        ));
    }

    #[test]
    fn test_build_with_xref_stream_keeps_a_generation_wider_than_a_byte() {
        let source = with_info_at_generation(create_plain_pdf(None), None, 300);
        assert_info_at_generation(source.clone(), None, 300, b"Generation one");
        let doc = open(source, None);
        let modifier = DocumentModifier::from_document(&doc).unwrap();
        assert_info_at_generation(
            modifier.build_with_xref_stream(&[]).unwrap(),
            None,
            300,
            b"Generation one",
        );
    }

    #[test]
    fn test_incremental_save_keeps_a_source_generation() {
        for (source, password) in generation_one_sources() {
            let doc = open(source.clone(), password);
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.set_info(b"Title", "Incremental");
            let bytes = incremental_save(&doc, modifier).unwrap();
            let appended = &bytes[source.len()..];
            let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
            let header = format!("{info_num} 1 obj");
            assert!(
                appended
                    .windows(header.len())
                    .any(|w| w == header.as_bytes()),
                "appended /Info is not `{header}`"
            );
            assert_info_at_generation(bytes, password, 1, b"Incremental");
        }
    }

    #[test]
    fn test_set_object_at_a_number_no_longer_held_is_generation_zero() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.writer().objects.retain(|(n, _)| *n != info_num);
        modifier.set_object(info_num, PdfObject::String(b"new".to_vec()));
        let bytes = modifier.build().unwrap();
        let header = format!("\n{info_num} 0 obj");
        assert!(bytes.windows(header.len()).any(|w| w == header.as_bytes()));
        let reopened = PdfDocument::from_bytes(bytes).unwrap();
        assert!(matches!(
            reopened.xref.get(info_num),
            Some(crate::xref::XrefEntry::InUse { gen_num: 0, .. })
        ));
    }

    /// `create_plain_pdf(None)` with an update section that redefines its
    /// catalog, unchanged, at generation 1, the trailer's `/Root` reading
    /// `N 1 R`.
    fn with_catalog_at_generation_one() -> Vec<u8> {
        use std::io::Write;
        let source = create_plain_pdf(None);
        let doc = PdfDocument::from_bytes(source.clone()).unwrap();
        let catalog_num = doc.catalog_ref().unwrap().obj_num;
        let catalog = doc.resolve(doc.catalog_ref().unwrap()).unwrap();

        let mut buf = source.clone();
        let offset = buf.len();
        writeln!(buf, "{catalog_num} 1 obj").unwrap();
        crate::writer::serialize::serialize_object(&mut buf, &catalog).unwrap();
        write!(buf, "\nendobj\n").unwrap();
        let xref_offset = buf.len();
        write!(
            buf,
            "xref\n{catalog_num} 1\n{offset:010} 00001 n \ntrailer\n"
        )
        .unwrap();
        let trailer = incremental_trailer(
            doc.trailer(),
            catalog_num + 1,
            &IndirectRef {
                obj_num: catalog_num,
                gen_num: 1,
            },
            None,
            crate::xref::find_startxref(&source).unwrap(),
        );
        crate::writer::serialize::serialize_dict(&mut buf, &trailer).unwrap();
        write!(buf, "\nstartxref\n{xref_offset}\n%%EOF\n").unwrap();
        buf
    }

    /// The trailer's `/Root` of `bytes` resolves to a catalog.
    fn assert_root_is_a_catalog(bytes: Vec<u8>) {
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        let root = doc.catalog_ref().unwrap().clone();
        match doc.resolve(&root).unwrap() {
            PdfObject::Dict(d) => assert_eq!(d.get_name(b"Type"), Some(b"Catalog".as_slice())),
            other => panic!("/Root {} {} R is {other:?}", root.obj_num, root.gen_num),
        }
    }

    #[test]
    fn test_catalog_at_generation_one_source_reads_its_root() {
        let bytes = with_catalog_at_generation_one();
        let doc = PdfDocument::from_bytes(bytes.clone()).unwrap();
        assert_eq!(doc.catalog_ref().unwrap().gen_num, 1);
        assert_root_is_a_catalog(bytes);
    }

    #[test]
    fn test_catalog_ref_is_the_root_the_modifier_writes() {
        let doc = PdfDocument::from_bytes(with_catalog_at_generation_one()).unwrap();
        let catalog_num = doc.catalog_ref().unwrap().obj_num;
        let catalog = doc.resolve(doc.catalog_ref().unwrap()).unwrap();
        let written_root = |modifier: DocumentModifier| {
            let bytes = modifier.build().unwrap();
            PdfDocument::from_bytes(bytes)
                .unwrap()
                .catalog_ref()
                .unwrap()
                .clone()
        };

        let held = DocumentModifier::from_document(&doc).unwrap();
        let reported = held.catalog_ref();
        assert_eq!(
            reported,
            IndirectRef {
                obj_num: catalog_num,
                gen_num: 1
            }
        );
        assert_eq!(reported, written_root(held));

        let mut set_again = DocumentModifier::from_document(&doc).unwrap();
        set_again
            .writer()
            .objects
            .retain(|(n, _)| *n != catalog_num);
        set_again.set_object(catalog_num, catalog);
        let reported = set_again.catalog_ref();
        assert_eq!(reported, written_root(set_again));
    }

    #[test]
    fn test_incremental_save_keeps_the_root_of_an_unchanged_catalog_at_generation_one() {
        let doc = PdfDocument::from_bytes(with_catalog_at_generation_one()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "Changed");
        let bytes = incremental_save(&doc, modifier).unwrap();
        let reopened = PdfDocument::from_bytes(bytes.clone()).unwrap();
        assert_eq!(reopened.catalog_ref().unwrap().gen_num, 1);
        assert_root_is_a_catalog(bytes);
    }

    #[test]
    fn test_set_info_when_the_source_info_is_not_held_is_read_through_the_trailer() {
        for (source, password) in generation_one_sources() {
            let doc = open(source, password);
            let info_num = doc.trailer().get_ref(b"Info").unwrap().obj_num;
            let make = || {
                let mut modifier = DocumentModifier::from_document(&doc).unwrap();
                modifier.writer().objects.retain(|(n, _)| *n != info_num);
                modifier.set_info(b"Title", "Rebuilt");
                modifier.preserve_encryption();
                modifier
            };
            let rewritten = open(make().build().unwrap(), password);
            assert_eq!(
                info_title(&rewritten),
                Some(PdfObject::String(b"Rebuilt".to_vec()))
            );
            let appended = open(incremental_save(&doc, make()).unwrap(), password);
            assert_eq!(
                info_title(&appended),
                Some(PdfObject::String(b"Rebuilt".to_vec()))
            );
        }
    }

    #[test]
    fn test_catalog_set_when_the_source_catalog_is_not_held_is_read_through_the_trailer() {
        let source = with_catalog_at_generation_one();
        let doc = PdfDocument::from_bytes(source).unwrap();
        let catalog_num = doc.catalog_ref().unwrap().obj_num;
        let catalog = doc.resolve(doc.catalog_ref().unwrap()).unwrap();
        let make = || {
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            modifier.writer().objects.retain(|(n, _)| *n != catalog_num);
            modifier.set_object(catalog_num, catalog.clone());
            modifier
        };
        assert_root_is_a_catalog(make().build().unwrap());
        assert_root_is_a_catalog(make().build_with_xref_stream(&[]).unwrap());

        // The catalog set to its source value, and /Info changed.
        let mut modifier = make();
        modifier.set_info(b"Title", "Changed");
        let bytes = incremental_save(&doc, modifier).unwrap();
        assert_root_is_a_catalog(bytes.clone());
        assert_eq!(
            info_title(&PdfDocument::from_bytes(bytes).unwrap()),
            Some(PdfObject::String(b"Changed".to_vec()))
        );
    }

    #[test]
    fn redacting_every_page_reads_each_page_at_most_twice() {
        const PAGES: usize = 12;
        let stream = |entries: &str, content: &str| {
            let length = content.len();
            format!("<< /Length {length} {entries} >>\nstream\n{content}\nendstream")
        };
        let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 \
                     /ColorSpace /DeviceGray";
        let [pages, contents, images] = [5, 5 + PAGES, 5 + 2 * PAGES];
        let references = |first: usize, name: &str| -> String {
            let reference = |i| match name {
                "" => format!("{} 0 R ", first + i),
                name => format!("/{name}{i} {} 0 R ", first + i),
            };
            (0..PAGES).map(reference).collect()
        };
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Count {PAGES} /Kids [{}] /MediaBox [0 0 9 9] >>",
                references(pages, "")
            ),
            format!("<< /XObject << {} >> >>", references(images, "Im")),
            "<< /Type /Annot /Subtype /Redact /Rect [0 0 9 9] >>".to_string(),
        ];
        bodies.extend((0..PAGES).map(|i| {
            let contents = contents + i;
            format!(
                "<< /Type /Page /Parent 2 0 R /Resources 3 0 R /Annots [4 0 R] \
                 /Contents {contents} 0 R >>"
            )
        }));
        bodies.extend((0..PAGES).map(|i| stream("", &format!("q 9 0 0 9 0 0 cm /Im{i} Do Q"))));
        bodies.extend((0..PAGES).map(|_| stream(image, "a")));
        let doc = document_of(&bodies);

        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        for page in 0..PAGES {
            crate::annot::redact::apply_redactions(&mut modifier, &doc, page).unwrap();
        }
        let read = modifier.page_uses.pages_read;
        assert!(read >= PAGES - 1, "{read} pages read");
        assert!(read <= 2 * PAGES, "{read} pages read");
    }

    #[test]
    fn test_add_object_after_from_document_is_generation_zero() {
        let (source, _) = generation_one_sources().remove(0);
        let doc = open(source, None);
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let added = modifier.add_object(PdfObject::String(b"added".to_vec()));
        assert_eq!(added.gen_num, 0);
        let text = format!("\n{} 0 obj", added.obj_num);
        let bytes = modifier.build().unwrap();
        assert!(bytes.windows(text.len()).any(|w| w == text.as_bytes()));
    }
}

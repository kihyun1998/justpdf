#![doc(
    html_logo_url = "https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/icons/justpdf-icon-light-128.png"
)]
#![doc(
    html_favicon_url = "https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/favicon/favicon-32.png"
)]

mod error;

use error::Thrown;
use justpdf_core::writer::{DocumentMerger, DocumentModifier};
use justpdf_core::{JustPdfError, PdfDocument};
use wasm_bindgen::prelude::*;

/// A PDF document handle for use from JavaScript.
#[wasm_bindgen]
pub struct WasmDocument {
    inner: PdfDocument,
}

#[wasm_bindgen]
impl WasmDocument {
    /// Open a PDF from a Uint8Array.
    #[wasm_bindgen(constructor)]
    pub fn new(data: &[u8]) -> Result<WasmDocument, Thrown> {
        let inner = PdfDocument::from_bytes(data.to_vec())?;
        Ok(Self { inner })
    }

    /// Number of pages.
    #[wasm_bindgen(getter)]
    pub fn page_count(&self) -> Result<usize, Thrown> {
        Ok(justpdf_core::page::page_count(&self.inner)?)
    }

    /// PDF version string.
    #[wasm_bindgen(getter)]
    pub fn version(&self) -> String {
        format!("{}.{}", self.inner.version.0, self.inner.version.1)
    }

    /// Whether the document is encrypted.
    #[wasm_bindgen(getter)]
    pub fn is_encrypted(&self) -> bool {
        self.inner.is_encrypted()
    }

    /// Authenticate with a password.
    pub fn authenticate(&mut self, password: &str) -> Result<(), Thrown> {
        Ok(self.inner.authenticate(password.as_bytes())?)
    }

    /// Extract text from all pages.
    pub fn text(&self) -> Result<String, Thrown> {
        Ok(justpdf_core::text::extract_all_text_string(&self.inner)?)
    }

    /// Extract text from a specific page (0-based).
    pub fn page_text(&self, index: usize) -> Result<String, Thrown> {
        let info = justpdf_core::page::get_page(&self.inner, index)?;
        Ok(justpdf_core::text::extract_page_text_string(
            &self.inner,
            &info,
        )?)
    }

    /// Render a page to PNG bytes (returned as Uint8Array).
    pub fn render_page_png(&self, index: usize, dpi: f64) -> Result<Vec<u8>, Thrown> {
        let opts = justpdf_render::RenderOptions {
            dpi,
            format: justpdf_render::OutputFormat::Png,
            ..Default::default()
        };
        Ok(justpdf_render::render_page(&self.inner, index, &opts)?)
    }

    /// Get page width in points: the width of the visible box (CropBox, else
    /// MediaBox) before rotation. Where `page_rotation` gives 90 or 270, the
    /// rendered image is `page_height` wide and `page_width` tall.
    pub fn page_width(&self, index: usize) -> Result<f64, Thrown> {
        let info = justpdf_core::page::get_page(&self.inner, index)?;
        let r = info.crop_box.unwrap_or(info.media_box);
        Ok(r.width())
    }

    /// Get page height in points: the height of the visible box (CropBox, else
    /// MediaBox) before rotation. Where `page_rotation` gives 90 or 270, the
    /// rendered image is `page_height` wide and `page_width` tall.
    pub fn page_height(&self, index: usize) -> Result<f64, Thrown> {
        let info = justpdf_core::page::get_page(&self.inner, index)?;
        let r = info.crop_box.unwrap_or(info.media_box);
        Ok(r.height())
    }

    /// Get the rotation a page is rendered with, in degrees clockwise: 0, 90,
    /// 180 or 270. A `/Rotate` of -90 gives 270; one that is not a multiple of
    /// 90 gives 0.
    pub fn page_rotation(&self, index: usize) -> Result<u32, Thrown> {
        let info = justpdf_core::page::get_page(&self.inner, index)?;
        Ok(justpdf_core::page::normalize_rotation(info.rotate) as u32)
    }

    /// Whether the document says its signatures survive only an append
    /// (`/SigFlags` AppendOnly): `unlocked_copy` and a merge then need
    /// `allow_invalidating_signatures`.
    #[wasm_bindgen(getter)]
    pub fn signatures_append_only(&self) -> Result<bool, Thrown> {
        Ok(justpdf_core::sign::signatures_append_only(self.unlocked()?))
    }

    /// Whether the document has outlines (bookmarks). A merge leaves them out.
    #[wasm_bindgen(getter)]
    pub fn has_outlines(&self) -> Result<bool, Thrown> {
        Ok(justpdf_core::outline::has_outlines(self.unlocked()?)?)
    }

    /// Whether the document has form fields, signature fields included. A
    /// merged page shows them as they look, but they are no longer a form.
    #[wasm_bindgen(getter)]
    pub fn has_form_fields(&self) -> Result<bool, Thrown> {
        Ok(justpdf_core::form::has_form_fields(self.unlocked()?)?)
    }

    /// Whether files are attached to the document. A merge leaves them out.
    #[wasm_bindgen(getter)]
    pub fn has_attachments(&self) -> Result<bool, Thrown> {
        let files = justpdf_core::embedded_file::read_embedded_files(self.unlocked()?)?;
        Ok(!files.is_empty())
    }

    /// Write a copy that opens without a password and is not encrypted.
    /// Anyone who has the copy can read it. An object that cannot be read is
    /// left out of it.
    ///
    /// Where `signatures_append_only` is true the copy invalidates the
    /// signatures and throws `signed_document`, unless
    /// `allow_invalidating_signatures` is true.
    pub fn unlocked_copy(
        &self,
        allow_invalidating_signatures: Option<bool>,
    ) -> Result<Vec<u8>, Thrown> {
        let mut modifier = DocumentModifier::from_document(self.unlocked()?)?;
        if allow_invalidating_signatures == Some(true) {
            modifier.allow_invalidating_signatures();
        }
        Ok(modifier.build()?)
    }

    /// Get document title.
    pub fn title(&self) -> Option<String> {
        self.get_info_string(b"Title")
    }

    /// Get document author.
    pub fn author(&self) -> Option<String> {
        self.get_info_string(b"Author")
    }
}

impl WasmDocument {
    fn unlocked(&self) -> Result<&PdfDocument, JustPdfError> {
        if !self.inner.is_authenticated() {
            return Err(JustPdfError::EncryptedDocument);
        }
        Ok(&self.inner)
    }

    fn get_info_string(&self, key: &[u8]) -> Option<String> {
        let trailer = self.inner.trailer();
        let info_ref = trailer.get_ref(b"Info")?;
        let info_obj = self.inner.resolve(info_ref).ok()?;
        let info_dict = info_obj.as_dict()?;
        match info_dict.get(key)? {
            justpdf_core::PdfObject::String(s) => Some(String::from_utf8_lossy(s).to_string()),
            _ => None,
        }
    }
}

/// Builds one new PDF from documents and photos, in the order they are added.
///
/// The output is not encrypted, also where an input was: anyone who has it can
/// read it. It holds the pages of the inputs and no outlines, form, signatures,
/// attachments or page labels.
///
/// An error one input caused has an `index`: the position of the input among
/// everything added, counted from 0. An input that could not be added is not
/// counted, and the merger stays usable.
#[wasm_bindgen]
pub struct WasmMerger {
    inner: DocumentMerger,
}

#[wasm_bindgen]
impl WasmMerger {
    #[wasm_bindgen(constructor)]
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            inner: DocumentMerger::new(),
        }
    }

    /// Add every page of a document. An encrypted one must be authenticated
    /// first, or `encrypted_document` is thrown.
    pub fn add_document(&mut self, document: &WasmDocument) -> Result<(), Thrown> {
        Ok(self.inner.add_document(&document.inner)?)
    }

    /// Add a JPEG or a PNG as a page of its own: in its own proportions, as
    /// large as an A4 sheet holds, without margins. A JPEG is turned upright
    /// by its EXIF orientation; an orientation in a PNG is not read. An image
    /// that cannot be shown correctly throws `invalid_image`.
    pub fn add_image(&mut self, data: &[u8]) -> Result<(), Thrown> {
        Ok(self.inner.add_image(data)?)
    }

    /// Write the merged PDF. Throws `empty_merge` where nothing was added, and
    /// `signed_document` where `signatures_append_only` is true for an input,
    /// unless `allow_invalidating_signatures` is true. The merger can be built
    /// again after either.
    pub fn build(
        &mut self,
        allow_invalidating_signatures: Option<bool>,
    ) -> Result<Vec<u8>, Thrown> {
        let allowed = allow_invalidating_signatures == Some(true);
        Ok(self.inner.build(allowed)?)
    }
}

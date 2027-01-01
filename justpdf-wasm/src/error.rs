use justpdf_core::JustPdfError;
use justpdf_render::RenderError;
use wasm_bindgen::prelude::*;

#[wasm_bindgen(typescript_custom_section)]
const ERROR_TYPE: &str = r#"
/** What every function of this package throws. */
export interface JustPdfError extends Error {
  code:
    | 'incorrect_password'
    | 'encrypted_document'
    | 'signed_document'
    | 'invalid_image'
    | 'empty_merge'
    | 'page_out_of_range'
    | 'pdf_error';
  /** The merge input that caused it, counted from 0. Absent for any other error. */
  index?: number;
}
"#;

/// A JS `Error` with a `code`, and an `index` where one merge input caused it.
pub struct Thrown(js_sys::Error);

impl Thrown {
    fn new(message: &str, code: &str) -> Self {
        let error = js_sys::Error::new(message);
        set(&error, "code", &code.into());
        Self(error)
    }
}

impl From<JustPdfError> for Thrown {
    fn from(error: JustPdfError) -> Self {
        let message = error.to_string();
        match error {
            JustPdfError::MergeInput { index, source } => {
                let thrown = Self::new(&message, code(&source));
                set(&thrown.0, "index", &(index as f64).into());
                thrown
            }
            error => Self::new(&message, code(&error)),
        }
    }
}

impl From<RenderError> for Thrown {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Core(error) => error.into(),
            error => Self::new(&error.to_string(), "pdf_error"),
        }
    }
}

impl From<Thrown> for JsValue {
    fn from(thrown: Thrown) -> Self {
        thrown.0.into()
    }
}

fn code(error: &JustPdfError) -> &'static str {
    match error {
        JustPdfError::IncorrectPassword => "incorrect_password",
        JustPdfError::EncryptedDocument => "encrypted_document",
        JustPdfError::SignedDocument => "signed_document",
        JustPdfError::InvalidImage { .. } => "invalid_image",
        JustPdfError::EmptyMerge => "empty_merge",
        JustPdfError::PageOutOfRange { .. } => "page_out_of_range",
        _ => "pdf_error",
    }
}

fn set(error: &js_sys::Error, key: &str, value: &JsValue) {
    let is_set = js_sys::Reflect::set(error, &key.into(), value);
    debug_assert!(is_set.is_ok());
}

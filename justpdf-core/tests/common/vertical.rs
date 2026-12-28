use justpdf_core::text::PageText;

use crate::to_unicode::{IDENTITY, to_unicode_page};

pub fn vertical_page(metrics: &str, content: &str) -> PageText {
    to_unicode_page("Identity-V", metrics, IDENTITY, content)
}

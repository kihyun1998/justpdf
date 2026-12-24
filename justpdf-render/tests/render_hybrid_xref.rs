//! A page that only the hidden xref stream of a hybrid-reference file lists
//! is drawn (ISO 32000-2 §7.5.8.4, #53).

mod common;
#[path = "../../justpdf-core/tests/common/hybrid.rs"]
mod hybrid;

use common::{RED, rgb};
use hybrid::{Free, hidden_page};
use justpdf_core::PdfDocument;

#[test]
fn a_page_only_in_the_hidden_stream_is_drawn() {
    for listed in [None, Some(Free)] {
        let doc = PdfDocument::from_bytes(hidden_page(listed)).unwrap();
        assert_eq!(rgb(&doc, 50, 50), RED);
    }
}

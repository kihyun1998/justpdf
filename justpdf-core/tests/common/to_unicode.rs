use justpdf_core::text::PageText;

use crate::type0::{cid_font, stream, type0_page};

pub const IDENTITY: &str = "1 beginbfrange <0000> <FFFF> <0000> endbfrange";

pub fn to_unicode_page(encoding: &str, metrics: &str, map: &str, content: &str) -> PageText {
    let to_unicode = stream(
        "",
        &format!("1 begincodespacerange <0000> <FFFF> endcodespacerange {map}"),
    );
    type0_page(
        &format!("/Encoding /{encoding} /DescendantFonts [6 0 R] /ToUnicode 7 0 R"),
        content,
        &[cid_font(metrics), to_unicode],
    )
}

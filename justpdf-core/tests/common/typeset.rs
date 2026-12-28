use justpdf_core::text::PageText;

use crate::to_unicode::{IDENTITY, to_unicode_page};

pub fn lines_at(x: f64, top: f64, lines: &[&str]) -> String {
    (0..)
        .zip(lines)
        .map(|(i, text)| {
            let codes: String = text.encode_utf16().map(|c| format!("{c:04X}")).collect();
            format!("1 0 0 1 {x} {} Tm <{codes}> Tj ", top - 12.0 * f64::from(i))
        })
        .collect()
}

pub fn page_of(content: &str) -> PageText {
    to_unicode_page("Identity-H", "/DW 600", IDENTITY, content)
}

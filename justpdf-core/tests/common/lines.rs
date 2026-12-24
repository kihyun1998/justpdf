use justpdf_core::text::PageText;

pub fn line_texts(page: &PageText) -> Vec<&str> {
    page.lines.iter().map(|l| l.text.as_str()).collect()
}

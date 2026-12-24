pub fn page_tree_with_an_inner_count(
    root: &str,
    inner_count: usize,
    second_page: &str,
) -> Vec<(u32, String)> {
    let page = |parent, entries| {
        format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 200 200] {entries} >>")
    };
    vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()),
        (2, format!("<< /Type /Pages {root} >>")),
        (20, page(2, "")),
        (21, page(30, "")),
        (22, page(30, second_page)),
        (
            30,
            format!("<< /Type /Pages /Parent 2 0 R /Kids [21 0 R 22 0 R] /Count {inner_count} >>"),
        ),
    ]
}

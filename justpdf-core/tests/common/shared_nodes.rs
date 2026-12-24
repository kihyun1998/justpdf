pub const PAGES: usize = 16;

pub fn shared_node_page_tree() -> Vec<(u32, String)> {
    let mut objects = vec![(1, "<< /Type /Catalog /Pages 2 0 R >>".to_string())];
    let mut count = PAGES;
    let mut num = 2;
    while count > 1 {
        let next = num + 1;
        objects.push((
            num,
            format!("<< /Type /Pages /Kids [{next} 0 R {next} 0 R] /Count {count} >>"),
        ));
        count /= 2;
        num = next;
    }
    objects.push((num, "<< /Type /Page /MediaBox [0 0 100 100] >>".into()));
    objects
}

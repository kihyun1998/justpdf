use crate::sections::{Compressed, Entry, File, InUse};

pub const PAGE: u32 = 3;

/// A 100 x 100 page filled red. The page is in an object stream that only the
/// hidden xref stream lists; `listed` is what the table says about it.
pub fn hidden_page(listed: Option<Entry>) -> Vec<u8> {
    let mut file = File::new();
    let mut table = vec![
        (
            1,
            InUse(file.object(1, "<< /Type /Catalog /Pages 2 0 R >>")),
        ),
        (
            2,
            InUse(file.object(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
        ),
        (
            4,
            InUse(file.object(
                4,
                "<< /Length 25 >>\nstream\n1 0 0 rg 0 0 100 100 re f\nendstream",
            )),
        ),
    ];
    table.extend(listed.map(|entry| (PAGE, entry)));
    let container = file.object_stream(
        5,
        PAGE,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>",
    );
    let hidden = file.xref_stream(
        6,
        &[
            (
                PAGE,
                Compressed {
                    container: 5,
                    index: 0,
                },
            ),
            (5, InUse(container)),
        ],
        "/Root 9 0 R /Prev 7 /Hidden true",
    );
    let startxref = file.table(&table, &format!("/XRefStm {hidden}"));
    file.finish(startxref)
}

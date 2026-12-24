#[derive(Clone, Copy)]
pub enum Entry {
    Free,
    InUse(usize),
    Compressed { container: u32, index: u32 },
}
pub use Entry::{Compressed, Free, InUse};

pub struct File {
    pub bytes: Vec<u8>,
}

impl File {
    pub fn new() -> Self {
        Self {
            bytes: b"%PDF-1.7\n".to_vec(),
        }
    }

    pub fn object(&mut self, num: u32, body: &str) -> usize {
        self.object_bytes(num, body.as_bytes())
    }

    fn object_bytes(&mut self, num: u32, body: &[u8]) -> usize {
        let at = self.bytes.len();
        self.bytes
            .extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
        at
    }

    pub fn object_stream(&mut self, num: u32, member: u32, body: &str) -> usize {
        let pairs = format!("{member} 0 ");
        self.object(
            num,
            &format!(
                "<< /Type /ObjStm /N 1 /First {} /Length {} >>\nstream\n{pairs}{body}\nendstream",
                pairs.len(),
                pairs.len() + body.len()
            ),
        )
    }

    pub fn xref_stream(&mut self, num: u32, entries: &[(u32, Entry)], keys: &str) -> usize {
        let mut index = String::new();
        let mut data = Vec::new();
        for (obj_num, entry) in entries {
            index += &format!("{obj_num} 1 ");
            let (kind, second, third) = match *entry {
                Free => (0u8, 0, 0),
                InUse(offset) => (1, offset as u32, 0),
                Compressed { container, index } => (2, container, index),
            };
            data.push(kind);
            data.extend_from_slice(&second.to_be_bytes());
            data.extend_from_slice(&third.to_be_bytes());
        }
        let mut body = format!(
            "<< /Type /XRef /W [1 4 4] /Index [{index}] /Size 20 {keys} /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        self.object_bytes(num, &body)
    }

    pub fn table(&mut self, entries: &[(u32, Entry)], keys: &str) -> usize {
        let at = self.bytes.len();
        let mut section = String::from("xref\n");
        for (obj_num, entry) in entries {
            section += &match *entry {
                Free => format!("{obj_num} 1\n0000000000 65535 f \n"),
                InUse(offset) => format!("{obj_num} 1\n{offset:010} 00000 n \n"),
                Compressed { .. } => panic!("a table has no compressed entries"),
            };
        }
        section += &format!("trailer\n<< /Size 20 /Root 1 0 R {keys} >>\n");
        self.bytes.extend_from_slice(section.as_bytes());
        at
    }

    pub fn finish(mut self, startxref: usize) -> Vec<u8> {
        self.bytes
            .extend_from_slice(format!("startxref\n{startxref}\n%%EOF\n").as_bytes());
        self.bytes
    }
}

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

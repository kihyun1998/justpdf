use std::borrow::Cow;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct DeclaredConformance {
    pub(crate) pdfa: Option<PdfA>,
    pub(crate) pdfua: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct PdfA {
    pub(crate) part: String,
    pub(crate) level: String,
}

pub(crate) fn declared_conformance(xmp: &[u8]) -> DeclaredConformance {
    let mut part = None;
    let mut level = None;
    let mut pdfua = None;
    each_property(&text(xmp), |name, value| {
        let declared = match name {
            "pdfaid:part" => &mut part,
            "pdfaid:conformance" => &mut level,
            "pdfuaid:part" => &mut pdfua,
            _ => return,
        };
        if declared.is_none() {
            *declared = Some(value.replace(|c: char| !c.is_ascii_alphanumeric(), ""))
                .filter(|value| !value.is_empty());
        }
    });
    DeclaredConformance {
        pdfa: part.map(|part| PdfA {
            part,
            level: level.unwrap_or_default().to_ascii_uppercase(),
        }),
        pdfua,
    }
}

fn text(xmp: &[u8]) -> Cow<'_, str> {
    let unit: fn([u8; 2]) -> u16 = match xmp {
        [0xFE, 0xFF, ..] | [0, b'<', ..] => u16::from_be_bytes,
        [0xFF, 0xFE, ..] | [b'<', 0, ..] => u16::from_le_bytes,
        _ => return String::from_utf8_lossy(xmp),
    };
    let units = xmp.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn each_property(xml: &str, mut visit: impl FnMut(&str, &str)) {
    const SKIPPED: [(&str, &str); 5] = [
        ("!--", "-->"),
        ("![CDATA[", "]]>"),
        ("!", ">"),
        ("?", "?>"),
        ("/", ">"),
    ];
    let mut rest = xml;
    while let Some((_, tag)) = rest.split_once('<') {
        if let Some((open, close)) = SKIPPED.iter().find(|(open, _)| tag.starts_with(open)) {
            rest = tag[open.len()..]
                .split_once(close)
                .map_or("", |(_, after)| after);
            continue;
        }
        let name_end = tag
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(tag.len());
        let (name, mut attributes) = tag.split_at(name_end);
        rest = loop {
            attributes = attributes.trim_start();
            if let Some(after) = attributes.strip_prefix("/>") {
                break after;
            }
            if let Some(after) = attributes.strip_prefix('>') {
                let text = after.split('<').next().unwrap_or_default();
                visit(name, text);
                break after;
            }
            let Some((attribute, value, after)) = attribute(attributes) else {
                return;
            };
            visit(attribute, value);
            attributes = after;
        };
    }
}

fn attribute(text: &str) -> Option<(&str, &str, &str)> {
    let (name, value) = text.split_once('=')?;
    let value = value.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (value, after) = value[1..].split_once(quote)?;
    Some((name.trim_end(), value, after))
}

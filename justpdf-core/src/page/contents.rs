use std::borrow::Cow;
use std::ops::Range;

use crate::error::Result;
use crate::object::{IndirectRef, PdfDict, PdfObject};

#[derive(Default)]
pub(crate) struct PageContent {
    pub(crate) bytes: Vec<u8>,
    pub(crate) streams: Vec<(u32, Range<usize>)>,
    pub(crate) skipped_an_entry: bool,
}

impl PageContent {
    pub(crate) fn stream_numbers(&self) -> impl Iterator<Item = u32> + '_ {
        self.streams.iter().map(|(obj_num, _)| *obj_num)
    }
}

pub(crate) fn read_page_content<'a>(
    contents: Option<&PdfObject>,
    load: impl Fn(&IndirectRef) -> Result<Cow<'a, PdfObject>>,
    decode: impl Fn(&PdfDict, &[u8]) -> Result<Vec<u8>>,
) -> Result<PageContent> {
    let mut content = PageContent::default();
    let Some(contents) = contents.filter(|contents| !contents.is_null()) else {
        return Ok(content);
    };
    let mut read = |entry: &PdfObject, value: &PdfObject| -> Result<()> {
        let (PdfObject::Reference(r), PdfObject::Stream { dict, data }) = (entry, value) else {
            content.skipped_an_entry = true;
            return Ok(());
        };
        let start = content.bytes.len();
        content.bytes.extend(decode(dict, data)?);
        content
            .streams
            .push((r.obj_num, start..content.bytes.len()));
        content.bytes.push(b'\n');
        Ok(())
    };
    match &*value_of(contents, &load)? {
        PdfObject::Array(entries) => {
            for entry in entries {
                read(entry, &*value_of(entry, &load)?)?;
            }
        }
        value => read(contents, value)?,
    }
    Ok(content)
}

fn value_of<'e, 'a: 'e>(
    entry: &'e PdfObject,
    load: &impl Fn(&IndirectRef) -> Result<Cow<'a, PdfObject>>,
) -> Result<Cow<'e, PdfObject>> {
    match entry {
        PdfObject::Reference(r) => load(r),
        direct => Ok(Cow::Borrowed(direct)),
    }
}

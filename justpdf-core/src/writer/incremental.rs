use std::io::Write;

use crate::error::{JustPdfError, Result};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::writer::object_stream::write_xref_stream_object;
use crate::writer::serialize::{serialize_dict, serialize_object};
use crate::xref::{Xref, XrefEntry, is_table_at};

pub(crate) struct UpdateSection<'a> {
    pub(crate) previous: &'a Xref,
    pub(crate) previous_startxref: usize,
    pub(crate) written: Vec<(IndirectRef, usize)>,
    pub(crate) removed: Vec<u32>,
    pub(crate) root: &'a IndirectRef,
    pub(crate) new_info: Option<&'a IndirectRef>,
}

impl UpdateSection<'_> {
    pub(crate) fn append_to(self, buf: &mut Vec<u8>) -> Result<()> {
        let origin = self.previous.origin;
        let mut entries: Vec<(u32, XrefEntry)> = self
            .written
            .iter()
            .map(|(r, at)| (r.obj_num, in_use(at - origin, r.gen_num)))
            .chain(self.removed.iter().map(|num| (*num, REMOVED)))
            .collect();
        entries.sort_by_key(|(num, _)| *num);

        let section = buf.len() - origin;
        if is_table_at(&buf[origin..], self.previous_startxref) {
            self.write_table(buf, &entries)?;
        } else {
            self.write_stream(buf, entries, section)?;
        }
        write!(buf, "startxref\n{section}\n%%EOF\n")?;
        Ok(())
    }

    fn write_table(&self, buf: &mut Vec<u8>, entries: &[(u32, XrefEntry)]) -> Result<()> {
        writeln!(buf, "xref")?;
        for (num, entry) in entries {
            let [kind, field, gen_num] = entry.fields();
            let kind = if kind == 0 { 'f' } else { 'n' };
            writeln!(buf, "{num} 1\n{field:010} {gen_num:05} {kind} ")?;
        }
        let highest = entries.last().map_or(0, |(num, _)| *num);
        writeln!(buf, "trailer")?;
        serialize_dict(buf, &self.trailer(highest + 1))?;
        writeln!(buf)?;
        Ok(())
    }

    fn write_stream(
        &self,
        buf: &mut Vec<u8>,
        mut entries: Vec<(u32, XrefEntry)>,
        section: usize,
    ) -> Result<()> {
        let taken = entries.iter().map(|(num, _)| num);
        let (num, size) = self
            .previous
            .entries
            .keys()
            .chain(taken)
            .max()
            .and_then(|highest| Some((highest.checked_add(1)?, highest.checked_add(2)?)))
            .ok_or_else(|| JustPdfError::InvalidXref {
                offset: self.previous_startxref,
                detail: "no object number left for the cross-reference stream".into(),
            })?;
        entries.push((num, in_use(section, 0)));
        write_xref_stream_object(buf, num, self.trailer(size), entries.into_iter())
    }

    fn trailer(&self, size: u32) -> PdfDict {
        incremental_trailer(
            &self.previous.trailer,
            size,
            self.root,
            self.new_info,
            self.previous_startxref,
        )
    }
}

pub(crate) fn append_object(
    buf: &mut Vec<u8>,
    written: &mut Vec<(IndirectRef, usize)>,
    r: IndirectRef,
    obj: &PdfObject,
) -> Result<()> {
    let at = buf.len();
    writeln!(buf, "{} {} obj", r.obj_num, r.gen_num)?;
    serialize_object(buf, obj)?;
    write!(buf, "\nendobj\n")?;
    written.push((r, at));
    Ok(())
}

const REMOVED: XrefEntry = XrefEntry::Free {
    next_free: 0,
    gen_num: 65535,
};

fn in_use(offset: usize, gen_num: u16) -> XrefEntry {
    XrefEntry::InUse {
        offset: offset as u64,
        gen_num,
    }
}

/// The trailer of an incremental update section: every key of `previous` (the
/// trailer being updated) except the cross-reference-stream keys and
/// `/XRefStm`, with `/Size` raised to at least `size`, `/Root` and — when given —
/// `/Info` replaced, and `/Prev` set to `prev_offset`.
pub(super) fn incremental_trailer(
    previous: &PdfDict,
    size: u32,
    root: &IndirectRef,
    info: Option<&IndirectRef>,
    prev_offset: usize,
) -> PdfDict {
    const NOT_CARRIED: &[&[u8]] = &[
        b"Prev",
        b"XRefStm",
        b"Type",
        b"W",
        b"Index",
        b"Filter",
        b"DecodeParms",
        b"Length",
        b"F",
        b"FFilter",
        b"FDecodeParms",
        b"DL",
    ];

    let mut trailer = PdfDict::new();
    for (key, value) in previous.iter() {
        if !NOT_CARRIED.contains(&key.as_slice()) {
            trailer.insert(key.clone(), value.clone());
        }
    }
    let previous_size = previous.get_i64(b"Size").unwrap_or(0);
    trailer.insert(
        b"Size".to_vec(),
        PdfObject::Integer(previous_size.max(i64::from(size))),
    );
    trailer.insert(b"Root".to_vec(), PdfObject::Reference(root.clone()));
    if let Some(info) = info {
        trailer.insert(b"Info".to_vec(), PdfObject::Reference(info.clone()));
    }
    trailer.insert(b"Prev".to_vec(), PdfObject::Integer(prev_offset as i64));
    trailer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_incremental_trailer_copies_previous_keys() {
        let mut previous = PdfDict::new();
        for (key, value) in [
            (&b"Size"[..], PdfObject::Integer(40)),
            (
                b"Root",
                PdfObject::Reference(IndirectRef {
                    obj_num: 1,
                    gen_num: 0,
                }),
            ),
            (
                b"Info",
                PdfObject::Reference(IndirectRef {
                    obj_num: 2,
                    gen_num: 0,
                }),
            ),
            (
                b"Encrypt",
                PdfObject::Reference(IndirectRef {
                    obj_num: 3,
                    gen_num: 0,
                }),
            ),
            (
                b"ID",
                PdfObject::Array(vec![
                    PdfObject::String(vec![1; 16]),
                    PdfObject::String(vec![2; 16]),
                ]),
            ),
            (b"Custom", PdfObject::Name(b"Kept".to_vec())),
            (b"Prev", PdfObject::Integer(9)),
            (b"XRefStm", PdfObject::Integer(99)),
            (b"Type", PdfObject::Name(b"XRef".to_vec())),
            (b"W", PdfObject::Array(vec![PdfObject::Integer(1)])),
            (b"Index", PdfObject::Array(vec![PdfObject::Integer(0)])),
            (b"Filter", PdfObject::Name(b"FlateDecode".to_vec())),
            (b"DecodeParms", PdfObject::Dict(PdfDict::new())),
            (b"Length", PdfObject::Integer(12)),
        ] {
            previous.insert(key.to_vec(), value);
        }
        let root = IndirectRef {
            obj_num: 7,
            gen_num: 0,
        };

        let trailer = incremental_trailer(&previous, 20, &root, None, 1234);
        assert_eq!(trailer.get(b"Size"), Some(&PdfObject::Integer(40)));
        assert_eq!(
            trailer.get(b"Root"),
            Some(&PdfObject::Reference(root.clone()))
        );
        assert_eq!(trailer.get(b"Prev"), Some(&PdfObject::Integer(1234)));
        for key in [&b"Info"[..], b"Encrypt", b"ID", b"Custom"] {
            assert_eq!(
                trailer.get(key),
                previous.get(key),
                "/{}",
                String::from_utf8_lossy(key)
            );
        }
        for key in [
            &b"XRefStm"[..],
            b"Type",
            b"W",
            b"Index",
            b"Filter",
            b"DecodeParms",
            b"Length",
        ] {
            assert!(
                trailer.get(key).is_none(),
                "/{}",
                String::from_utf8_lossy(key)
            );
        }

        let info = IndirectRef {
            obj_num: 8,
            gen_num: 0,
        };
        let trailer = incremental_trailer(&previous, 50, &root, Some(&info), 1234);
        assert_eq!(trailer.get(b"Size"), Some(&PdfObject::Integer(50)));
        assert_eq!(trailer.get(b"Info"), Some(&PdfObject::Reference(info)));
    }
}

use std::io::Write;

use crate::error::{JustPdfError, Result};
use crate::object::{PdfDict, PdfObject};
use crate::writer::encode::encode_flate;
use crate::writer::serialize::serialize_object;
use crate::xref::XrefEntry;

/// Information about compressed objects for xref stream generation.
#[derive(Debug, Clone)]
pub struct CompressedObjInfo {
    /// Object number of the compressed object.
    pub obj_num: u32,
    /// Object number of the ObjStm that contains it.
    pub objstm_num: u32,
    /// Index of this object within the ObjStm.
    pub index: u32,
}

/// Result of packing objects into object streams.
pub struct PackResult {
    /// The resulting objects (ineligible + ObjStm containers).
    pub objects: Vec<(u32, PdfObject)>,
    /// Info about objects compressed into ObjStms (for xref stream type 2 entries).
    pub compressed: Vec<CompressedObjInfo>,
}

/// Pack eligible objects into object streams for compact PDF 1.5+ output.
///
/// Returns a new list of objects where small non-stream objects have been
/// packed into object stream containers, plus the remaining unpacked objects.
/// Every object in `objects` is taken to be at generation 0, and the
/// containers are numbered above the highest number in `objects`.
///
/// `catalog_obj_num` and `pages_root_obj_num` identify objects that must NOT
/// be packed (the catalog and pages tree root).
///
/// `encrypt_obj_num` optionally identifies the encryption dictionary, which
/// must also remain unpacked.
///
/// Returns an error when `max_objects_per_stream` is 0.
pub fn pack_object_streams(
    objects: &[(u32, PdfObject)],
    max_objects_per_stream: usize,
    catalog_obj_num: u32,
    pages_root_obj_num: Option<u32>,
    encrypt_obj_num: Option<u32>,
) -> Result<PackResult> {
    pack_objects(
        objects,
        max_objects_per_stream,
        |obj_num, obj| {
            is_eligible(
                obj_num,
                obj,
                catalog_obj_num,
                pages_root_obj_num,
                encrypt_obj_num,
            )
        },
        objects.iter().map(|(n, _)| *n).max().unwrap_or(0) + 1,
    )
}

/// Pack the objects `eligible` accepts into object streams of at most
/// `max_objects_per_stream` objects, the containers numbered consecutively
/// from `first_container_num`.
pub(crate) fn pack_objects(
    objects: &[(u32, PdfObject)],
    max_objects_per_stream: usize,
    eligible: impl Fn(u32, &PdfObject) -> bool,
    first_container_num: u32,
) -> Result<PackResult> {
    if max_objects_per_stream == 0 {
        return Err(JustPdfError::InvalidObject {
            offset: 0,
            detail: "an object stream must hold at least one object".into(),
        });
    }

    let mut packable: Vec<(u32, &PdfObject)> = Vec::new();
    let mut ineligible: Vec<(u32, PdfObject)> = Vec::new();

    for (obj_num, obj) in objects {
        if eligible(*obj_num, obj) {
            packable.push((*obj_num, obj));
        } else {
            ineligible.push((*obj_num, obj.clone()));
        }
    }

    if packable.is_empty() {
        return Ok(PackResult {
            objects: objects.to_vec(),
            compressed: Vec::new(),
        });
    }

    // Pack eligible objects in batches
    let mut result = ineligible;
    let mut compressed = Vec::new();

    let containers = (first_container_num..).zip(packable.chunks(max_objects_per_stream));
    for (objstm_num, chunk) in containers {
        let objstm = build_object_stream(chunk)?;
        result.push((objstm_num, objstm));

        for (index, (obj_num, _)) in chunk.iter().enumerate() {
            compressed.push(CompressedObjInfo {
                obj_num: *obj_num,
                objstm_num,
                index: index as u32,
            });
        }
    }

    Ok(PackResult {
        objects: result,
        compressed,
    })
}

/// Check whether an object is eligible for packing into an object stream.
pub(crate) fn is_eligible(
    obj_num: u32,
    obj: &PdfObject,
    catalog_obj_num: u32,
    pages_root_obj_num: Option<u32>,
    encrypt_obj_num: Option<u32>,
) -> bool {
    // Must NOT be a stream object
    if obj.is_stream() {
        return false;
    }

    // Must NOT be the catalog
    if obj_num == catalog_obj_num {
        return false;
    }

    // Must NOT be the pages tree root
    if pages_root_obj_num == Some(obj_num) {
        return false;
    }

    // Must NOT be the encryption dictionary
    if encrypt_obj_num == Some(obj_num) {
        return false;
    }

    // Must NOT be a cross-reference stream (Type == XRef)
    if let PdfObject::Dict(d) = obj
        && d.get_name(b"Type") == Some(b"XRef")
    {
        return false;
    }

    // Null objects: technically eligible but not worth packing
    if obj.is_null() {
        return false;
    }

    true
}

/// Build a single object stream from a batch of (obj_num, object) pairs.
///
/// The stream content format is:
///   obj_num1 offset1 obj_num2 offset2 ... <data1> <data2> ...
///
/// where offsets are relative to /First (the byte position where object data starts).
fn build_object_stream(objects: &[(u32, &PdfObject)]) -> Result<PdfObject> {
    let n = objects.len();

    // First pass: serialize each object's data
    let mut object_data: Vec<Vec<u8>> = Vec::with_capacity(n);
    for (_obj_num, obj) in objects {
        let mut buf = Vec::new();
        serialize_object(&mut buf, obj)?;
        object_data.push(buf);
    }

    // Compute offsets (relative to start of object data section)
    let mut offsets: Vec<usize> = Vec::with_capacity(n);
    let mut running_offset = 0usize;
    for data in &object_data {
        offsets.push(running_offset);
        running_offset += data.len();
        // Add a space separator between objects (except after the last)
        running_offset += 1;
    }

    // Build the index section: "obj_num1 offset1 obj_num2 offset2 ..."
    let mut index_section = Vec::new();
    for (i, (obj_num, _)) in objects.iter().enumerate() {
        if i > 0 {
            write!(index_section, " ")?;
        }
        write!(index_section, "{} {}", obj_num, offsets[i])?;
    }
    write!(index_section, " ")?; // trailing space before data

    let first = index_section.len();

    // Build the full stream content: index_section + object data
    let mut content = index_section;
    for (i, data) in object_data.iter().enumerate() {
        content.extend_from_slice(data);
        if i < n - 1 {
            content.push(b' ');
        }
    }

    // Compress the stream content
    let compressed = encode_flate(&content)?;

    let mut dict = PdfDict::new();
    dict.insert(b"Type".to_vec(), PdfObject::Name(b"ObjStm".to_vec()));
    dict.insert(b"N".to_vec(), PdfObject::Integer(n as i64));
    dict.insert(b"First".to_vec(), PdfObject::Integer(first as i64));
    dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

    Ok(PdfObject::Stream {
        dict,
        data: compressed,
    })
}

/// Write a cross-reference stream instead of a traditional xref table.
///
/// This is required when object streams are used (PDF 1.5+).
/// Returns the xref stream object and the byte offset where it was written.
pub fn write_xref_stream(
    buf: &mut Vec<u8>,
    offsets: &[(u32, usize)],
    compressed: &[CompressedObjInfo],
    catalog_ref: &crate::object::IndirectRef,
    info_ref: Option<&crate::object::IndirectRef>,
    xref_stm_obj_num: u32,
) -> Result<()> {
    write_xref_stream_with_generations(
        buf,
        offsets,
        &std::collections::HashMap::new(),
        compressed,
        catalog_ref,
        info_ref,
        xref_stm_obj_num,
    )
}

/// [`write_xref_stream`] with each in-use entry at its generation number in
/// `generations` (0 when absent).
pub(crate) fn write_xref_stream_with_generations(
    buf: &mut Vec<u8>,
    offsets: &[(u32, usize)],
    generations: &std::collections::HashMap<u32, u16>,
    compressed: &[CompressedObjInfo],
    catalog_ref: &crate::object::IndirectRef,
    info_ref: Option<&crate::object::IndirectRef>,
    xref_stm_obj_num: u32,
) -> Result<()> {
    let max_obj_num = offsets
        .iter()
        .map(|(n, _)| *n)
        .max()
        .unwrap_or(0)
        .max(xref_stm_obj_num)
        .max(compressed.iter().map(|c| c.obj_num).max().unwrap_or(0));
    let size = max_obj_num + 1;

    let mut offset_map = std::collections::HashMap::new();
    for (num, off) in offsets {
        offset_map.insert(*num, *off);
    }

    let mut compressed_map: std::collections::HashMap<u32, (u32, u32)> =
        std::collections::HashMap::new();
    for info in compressed {
        compressed_map.insert(info.obj_num, (info.objstm_num, info.index));
    }

    let xref_offset = buf.len();
    let free = |gen_num| XrefEntry::Free {
        next_free: 0,
        gen_num,
    };
    let entries = (0..size).map(|obj_num| {
        let entry = if obj_num == 0 {
            free(255)
        } else if let Some(&off) = offset_map.get(&obj_num) {
            XrefEntry::InUse {
                offset: off as u64,
                gen_num: crate::writer::generation_of(generations, obj_num),
            }
        } else if let Some(&(obj_stream_num, index_within)) = compressed_map.get(&obj_num) {
            XrefEntry::Compressed {
                obj_stream_num,
                index_within,
            }
        } else if obj_num == xref_stm_obj_num {
            XrefEntry::InUse {
                offset: xref_offset as u64,
                gen_num: 0,
            }
        } else {
            free(0)
        };
        (obj_num, entry)
    });

    let mut trailer = PdfDict::new();
    trailer.insert(b"Size".to_vec(), PdfObject::Integer(size as i64));
    trailer.insert(b"Root".to_vec(), PdfObject::Reference(catalog_ref.clone()));
    if let Some(info) = info_ref {
        trailer.insert(b"Info".to_vec(), PdfObject::Reference(info.clone()));
    }
    write_xref_stream_object(buf, xref_stm_obj_num, trailer, entries)?;
    write!(buf, "startxref\n{}\n%%EOF\n", xref_offset)?;

    Ok(())
}

pub(crate) fn write_xref_stream_object(
    buf: &mut Vec<u8>,
    obj_num: u32,
    trailer: PdfDict,
    entries: impl Iterator<Item = (u32, XrefEntry)> + Clone,
) -> Result<()> {
    let mut largest = [0; 3];
    for (_, entry) in entries.clone() {
        for (largest, field) in largest.iter_mut().zip(entry.fields()) {
            *largest = field.max(*largest);
        }
    }
    let widths = largest.map(bytes_needed);

    let mut data = Vec::new();
    let mut subsections: Vec<[i64; 2]> = Vec::new();
    for (num, entry) in entries {
        for (field, width) in entry.fields().into_iter().zip(widths) {
            write_field(&mut data, field, width);
        }
        let num = i64::from(num);
        match subsections.last_mut() {
            Some([first, count]) if *first + *count == num => *count += 1,
            _ => subsections.push([num, 1]),
        }
    }
    let data = encode_flate(&data)?;

    let integers =
        |values: &[i64]| PdfObject::Array(values.iter().map(|&n| PdfObject::Integer(n)).collect());
    let mut dict = trailer;
    dict.insert(b"Type".to_vec(), PdfObject::Name(b"XRef".to_vec()));
    dict.insert(b"W".to_vec(), integers(&widths.map(i64::from)));
    let every_number = [0, dict.get_i64(b"Size").unwrap_or(0)];
    if subsections != [every_number] {
        dict.insert(b"Index".to_vec(), integers(&subsections.concat()));
    }
    dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
    dict.insert(b"Length".to_vec(), PdfObject::Integer(data.len() as i64));

    writeln!(buf, "{obj_num} 0 obj")?;
    crate::writer::serialize::serialize_dict(buf, &dict)?;
    buf.extend_from_slice(b"\nstream\r\n");
    buf.extend_from_slice(&data);
    buf.extend_from_slice(b"\r\nendstream\nendobj\n");
    Ok(())
}

/// Compute the number of bytes needed to represent `val`.
fn bytes_needed(val: u64) -> u8 {
    (val.max(1).ilog2() / 8 + 1) as u8
}

/// Write a value as big-endian in exactly `width` bytes.
fn write_field(buf: &mut Vec<u8>, val: u64, width: u8) {
    for i in (0..width).rev() {
        buf.push(((val >> (8 * i as u64)) & 0xFF) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{IndirectRef, PdfDict, PdfObject};

    #[test]
    fn test_eligible_objects() {
        // Simple dict is eligible
        let dict = PdfObject::Dict(PdfDict::new());
        assert!(is_eligible(10, &dict, 1, Some(2), None));

        // Integer is eligible
        assert!(is_eligible(10, &PdfObject::Integer(42), 1, Some(2), None));

        // Array is eligible
        let arr = PdfObject::Array(vec![PdfObject::Integer(1)]);
        assert!(is_eligible(10, &arr, 1, Some(2), None));
    }

    #[test]
    fn test_ineligible_stream() {
        let stream = PdfObject::Stream {
            dict: PdfDict::new(),
            data: vec![1, 2, 3],
        };
        assert!(!is_eligible(10, &stream, 1, Some(2), None));
    }

    #[test]
    fn test_ineligible_catalog() {
        let dict = PdfObject::Dict(PdfDict::new());
        assert!(!is_eligible(1, &dict, 1, Some(2), None));
    }

    #[test]
    fn test_ineligible_pages_root() {
        let dict = PdfObject::Dict(PdfDict::new());
        assert!(!is_eligible(2, &dict, 1, Some(2), None));
    }

    #[test]
    fn test_ineligible_encrypt() {
        let dict = PdfObject::Dict(PdfDict::new());
        assert!(!is_eligible(5, &dict, 1, Some(2), Some(5)));
    }

    #[test]
    fn test_ineligible_xref_stream() {
        let mut d = PdfDict::new();
        d.insert(b"Type".to_vec(), PdfObject::Name(b"XRef".to_vec()));
        let obj = PdfObject::Dict(d);
        assert!(!is_eligible(10, &obj, 1, Some(2), None));
    }

    #[test]
    fn test_ineligible_null() {
        assert!(!is_eligible(10, &PdfObject::Null, 1, Some(2), None));
    }

    #[test]
    fn test_pack_object_streams_structure() {
        // Create a set of objects: catalog (1), pages root (2), and some simple objects
        let mut catalog = PdfDict::new();
        catalog.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));

        let mut pages = PdfDict::new();
        pages.insert(b"Type".to_vec(), PdfObject::Name(b"Pages".to_vec()));

        let objects = vec![
            (1, PdfObject::Dict(catalog)),
            (2, PdfObject::Dict(pages)),
            (3, PdfObject::Integer(42)),
            (4, PdfObject::String(b"hello".to_vec())),
            (
                5,
                PdfObject::Array(vec![PdfObject::Integer(1), PdfObject::Integer(2)]),
            ),
        ];

        let packed = pack_object_streams(&objects, 100, 1, Some(2), None).unwrap();

        // Catalog and pages root should remain as separate objects
        let catalog_entry = packed.objects.iter().find(|(n, _)| *n == 1);
        assert!(catalog_entry.is_some());
        let pages_entry = packed.objects.iter().find(|(n, _)| *n == 2);
        assert!(pages_entry.is_some());

        // Objects 3, 4, 5 should be packed into an object stream
        // So we shouldn't find them as standalone objects anymore
        let obj3 = packed.objects.iter().find(|(n, _)| *n == 3);
        assert!(obj3.is_none(), "object 3 should be packed");
        let obj4 = packed.objects.iter().find(|(n, _)| *n == 4);
        assert!(obj4.is_none(), "object 4 should be packed");

        // There should be an object stream (new obj num = 6)
        let objstm = packed.objects.iter().find(|(_, obj)| {
            if let PdfObject::Stream { dict, .. } = obj {
                dict.get_name(b"Type") == Some(b"ObjStm")
            } else {
                false
            }
        });
        assert!(objstm.is_some(), "should contain an object stream");

        let (_, stream_obj) = objstm.unwrap();
        if let PdfObject::Stream { dict, .. } = stream_obj {
            assert_eq!(dict.get_i64(b"N"), Some(3)); // 3 objects packed
            assert!(dict.get_i64(b"First").unwrap() > 0);
            assert_eq!(dict.get_name(b"Filter"), Some(b"FlateDecode".as_slice()));
        } else {
            panic!("expected stream object");
        }
    }

    #[test]
    fn test_pack_splits_by_max() {
        let mut objects = vec![
            (1, PdfObject::Dict(PdfDict::new())), // catalog
        ];
        // Add 5 eligible objects
        for i in 2..=6 {
            objects.push((i, PdfObject::Integer(i as i64)));
        }

        let packed = pack_object_streams(&objects, 2, 1, None, None).unwrap();

        // 5 eligible objects split into batches of 2 => 3 object streams
        let objstm_count = packed
            .objects
            .iter()
            .filter(|(_, obj)| {
                if let PdfObject::Stream { dict, .. } = obj {
                    dict.get_name(b"Type") == Some(b"ObjStm")
                } else {
                    false
                }
            })
            .count();
        assert_eq!(objstm_count, 3);
    }

    #[test]
    fn test_pack_no_eligible() {
        let stream = PdfObject::Stream {
            dict: PdfDict::new(),
            data: vec![1, 2, 3],
        };
        let objects = vec![
            (1, PdfObject::Dict(PdfDict::new())), // catalog
            (2, stream),
        ];

        let packed = pack_object_streams(&objects, 100, 1, None, None).unwrap();
        assert_eq!(packed.objects.len(), 2); // unchanged
    }

    #[test]
    fn test_build_object_stream_content() {
        use flate2::read::ZlibDecoder;
        use std::io::Read;

        let obj1 = PdfObject::Integer(42);
        let obj2 = PdfObject::String(b"test".to_vec());
        let items: Vec<(u32, &PdfObject)> = vec![(10, &obj1), (20, &obj2)];

        let result = build_object_stream(&items).unwrap();
        if let PdfObject::Stream { dict, data } = result {
            assert_eq!(dict.get_name(b"Type"), Some(b"ObjStm".as_slice()));
            assert_eq!(dict.get_i64(b"N"), Some(2));

            // Decompress and check the content structure
            let mut decoder = ZlibDecoder::new(&data[..]);
            let mut decompressed = Vec::new();
            decoder.read_to_end(&mut decompressed).unwrap();
            let text = String::from_utf8_lossy(&decompressed);

            // Should start with "10 0 20 <offset>" pattern
            assert!(
                text.starts_with("10 "),
                "content should start with first obj num: {}",
                text
            );
            assert!(
                text.contains("20 "),
                "content should contain second obj num"
            );
            // Should contain the serialized objects
            assert!(text.contains("42"), "content should contain integer 42");
            assert!(
                text.contains("(test)"),
                "content should contain string (test)"
            );
        } else {
            panic!("expected stream object");
        }
    }

    #[test]
    fn test_bytes_needed() {
        assert_eq!(bytes_needed(0), 1);
        assert_eq!(bytes_needed(255), 1);
        assert_eq!(bytes_needed(256), 2);
        assert_eq!(bytes_needed(65535), 2);
        assert_eq!(bytes_needed(65536), 3);
        assert_eq!(bytes_needed(0xFF_FFFF), 3);
        assert_eq!(bytes_needed(0x100_0000), 4);
        assert_eq!(bytes_needed(0xFFFF_FFFF), 4);
        assert_eq!(bytes_needed(0x1_0000_0000), 5);
        assert_eq!(bytes_needed(u64::MAX), 8);
    }

    #[test]
    fn test_write_field() {
        let mut buf = Vec::new();
        write_field(&mut buf, 0x1234, 2);
        assert_eq!(buf, vec![0x12, 0x34]);

        let mut buf = Vec::new();
        write_field(&mut buf, 42, 1);
        assert_eq!(buf, vec![42]);

        let mut buf = Vec::new();
        write_field(&mut buf, 0xABCDEF, 3);
        assert_eq!(buf, vec![0xAB, 0xCD, 0xEF]);
    }

    #[test]
    fn test_write_xref_stream() {
        let mut buf = Vec::new();
        // Write PDF header first
        buf.extend_from_slice(b"%PDF-1.5\n");

        let offsets = vec![(1, 20), (2, 100)];
        let catalog_ref = IndirectRef {
            obj_num: 1,
            gen_num: 0,
        };

        write_xref_stream(&mut buf, &offsets, &[], &catalog_ref, None, 3).unwrap();

        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("3 0 obj"));
        assert!(text.contains("/Type /XRef"));
        assert!(text.contains("/Root 1 0 R"));
        assert!(!text.contains("/Index"));
        assert!(text.contains("startxref"));
        assert!(text.contains("%%EOF"));
    }

    #[test]
    fn an_xref_stream_entry_past_4_gib_keeps_its_offset() {
        let past_4_gib = XrefEntry::InUse {
            offset: 0x1_2345_6789,
            gen_num: 0,
        };
        let mut trailer = PdfDict::new();
        trailer.insert(b"Size".to_vec(), PdfObject::Integer(3));
        let mut buf = b"%PDF-1.5\n".to_vec();
        write_xref_stream_object(&mut buf, 2, trailer, [(2, past_4_gib)].into_iter()).unwrap();
        buf.extend_from_slice(b"startxref\n9\n%%EOF\n");

        let xref = crate::xref::load_xref(&buf).unwrap();

        assert!(matches!(
            xref.get(2),
            Some(XrefEntry::InUse {
                offset: 0x1_2345_6789,
                gen_num: 0
            })
        ));
    }

    #[test]
    fn an_xref_stream_past_the_width_of_every_other_offset_keeps_its_own() {
        let mut buf = b"%PDF-1.5\n1 0 obj\n<< /Type /Catalog >>\nendobj\n".to_vec();
        buf.resize(256, b'\n');
        let catalog_ref = IndirectRef {
            obj_num: 1,
            gen_num: 0,
        };

        write_xref_stream(&mut buf, &[(1, 9)], &[], &catalog_ref, None, 2).unwrap();

        let doc = crate::parser::PdfDocument::from_bytes(buf).unwrap();
        let xref_stream = doc
            .resolve(&IndirectRef {
                obj_num: 2,
                gen_num: 0,
            })
            .unwrap();
        assert!(
            matches!(&xref_stream, PdfObject::Stream { dict, .. } if dict.get_name(b"Type") == Some(b"XRef")),
            "{xref_stream:?}"
        );
    }

    #[test]
    fn test_pack_object_streams_refuses_zero_objects_per_stream() {
        let objects = vec![(1, PdfObject::Integer(7)), (2, PdfObject::Integer(8))];
        assert!(matches!(
            pack_object_streams(&objects, 0, 99, None, None),
            Err(crate::error::JustPdfError::InvalidObject { .. })
        ));
    }
}

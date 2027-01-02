use std::io::Read;
use std::ops::RangeInclusive;
use std::sync::{Arc, OnceLock};

use super::{EncodingCMap, Parsed, named_cmap};

struct Bundled {
    name: &'static str,
    data: &'static [u8],
    cmap: OnceLock<EncodingCMap>,
}

macro_rules! bundled {
    ($($name:literal,)*) => {
        [$(Bundled {
            name: $name,
            data: include_bytes!(concat!("../../../cmaps/adobe/", $name, ".z")),
            cmap: OnceLock::new(),
        }),*]
    };
}

static BUNDLED: [Bundled; 189] = bundled![
    "78-EUC-H",
    "78-EUC-V",
    "78-H",
    "78-RKSJ-H",
    "78-RKSJ-V",
    "78-V",
    "78ms-RKSJ-H",
    "78ms-RKSJ-V",
    "83pv-RKSJ-H",
    "90ms-RKSJ-H",
    "90ms-RKSJ-V",
    "90msp-RKSJ-H",
    "90msp-RKSJ-V",
    "90pv-RKSJ-H",
    "90pv-RKSJ-V",
    "Add-H",
    "Add-RKSJ-H",
    "Add-RKSJ-V",
    "Add-V",
    "Adobe-CNS1-0",
    "Adobe-CNS1-1",
    "Adobe-CNS1-2",
    "Adobe-CNS1-3",
    "Adobe-CNS1-4",
    "Adobe-CNS1-5",
    "Adobe-CNS1-6",
    "Adobe-CNS1-7",
    "Adobe-GB1-0",
    "Adobe-GB1-1",
    "Adobe-GB1-2",
    "Adobe-GB1-3",
    "Adobe-GB1-4",
    "Adobe-GB1-5",
    "Adobe-GB1-6",
    "Adobe-Japan1-0",
    "Adobe-Japan1-1",
    "Adobe-Japan1-2",
    "Adobe-Japan1-3",
    "Adobe-Japan1-4",
    "Adobe-Japan1-5",
    "Adobe-Japan1-6",
    "Adobe-Japan1-7",
    "Adobe-KR-0",
    "Adobe-KR-1",
    "Adobe-KR-2",
    "Adobe-KR-3",
    "Adobe-KR-4",
    "Adobe-KR-5",
    "Adobe-KR-6",
    "Adobe-KR-7",
    "Adobe-KR-8",
    "Adobe-KR-9",
    "Adobe-Korea1-0",
    "Adobe-Korea1-1",
    "Adobe-Korea1-2",
    "Adobe-Manga1-0",
    "B5-H",
    "B5-V",
    "B5pc-H",
    "B5pc-V",
    "CNS-EUC-H",
    "CNS-EUC-V",
    "CNS1-H",
    "CNS1-V",
    "CNS2-H",
    "CNS2-V",
    "ETHK-B5-H",
    "ETHK-B5-V",
    "ETen-B5-H",
    "ETen-B5-V",
    "ETenms-B5-H",
    "ETenms-B5-V",
    "EUC-H",
    "EUC-V",
    "Ext-H",
    "Ext-RKSJ-H",
    "Ext-RKSJ-V",
    "Ext-V",
    "GB-EUC-H",
    "GB-EUC-V",
    "GB-H",
    "GB-V",
    "GBK-EUC-H",
    "GBK-EUC-V",
    "GBK2K-H",
    "GBK2K-V",
    "GBKp-EUC-H",
    "GBKp-EUC-V",
    "GBT-EUC-H",
    "GBT-EUC-V",
    "GBT-H",
    "GBT-V",
    "GBTpc-EUC-H",
    "GBTpc-EUC-V",
    "GBpc-EUC-H",
    "GBpc-EUC-V",
    "H",
    "HKdla-B5-H",
    "HKdla-B5-V",
    "HKdlb-B5-H",
    "HKdlb-B5-V",
    "HKgccs-B5-H",
    "HKgccs-B5-V",
    "HKm314-B5-H",
    "HKm314-B5-V",
    "HKm471-B5-H",
    "HKm471-B5-V",
    "HKscs-B5-H",
    "HKscs-B5-V",
    "Hankaku",
    "Hiragana",
    "Identity-H",
    "Identity-V",
    "KSC-EUC-H",
    "KSC-EUC-V",
    "KSC-H",
    "KSC-Johab-H",
    "KSC-Johab-V",
    "KSC-V",
    "KSCms-UHC-H",
    "KSCms-UHC-HW-H",
    "KSCms-UHC-HW-V",
    "KSCms-UHC-V",
    "KSCpc-EUC-H",
    "KSCpc-EUC-V",
    "Katakana",
    "NWP-H",
    "NWP-V",
    "RKSJ-H",
    "RKSJ-V",
    "Roman",
    "UniAKR-UTF16-H",
    "UniAKR-UTF32-H",
    "UniAKR-UTF8-H",
    "UniCNS-UCS2-H",
    "UniCNS-UCS2-V",
    "UniCNS-UTF16-H",
    "UniCNS-UTF16-V",
    "UniCNS-UTF32-H",
    "UniCNS-UTF32-V",
    "UniCNS-UTF8-H",
    "UniCNS-UTF8-V",
    "UniGB-UCS2-H",
    "UniGB-UCS2-V",
    "UniGB-UTF16-H",
    "UniGB-UTF16-V",
    "UniGB-UTF32-H",
    "UniGB-UTF32-V",
    "UniGB-UTF8-H",
    "UniGB-UTF8-V",
    "UniJIS-UCS2-H",
    "UniJIS-UCS2-HW-H",
    "UniJIS-UCS2-HW-V",
    "UniJIS-UCS2-V",
    "UniJIS-UTF16-H",
    "UniJIS-UTF16-V",
    "UniJIS-UTF32-H",
    "UniJIS-UTF32-V",
    "UniJIS-UTF8-H",
    "UniJIS-UTF8-V",
    "UniJIS2004-UTF16-H",
    "UniJIS2004-UTF16-V",
    "UniJIS2004-UTF32-H",
    "UniJIS2004-UTF32-V",
    "UniJIS2004-UTF8-H",
    "UniJIS2004-UTF8-V",
    "UniJISPro-UCS2-HW-V",
    "UniJISPro-UCS2-V",
    "UniJISPro-UTF8-V",
    "UniJISX0213-UTF32-H",
    "UniJISX0213-UTF32-V",
    "UniJISX02132004-UTF32-H",
    "UniJISX02132004-UTF32-V",
    "UniKS-UCS2-H",
    "UniKS-UCS2-V",
    "UniKS-UTF16-H",
    "UniKS-UTF16-V",
    "UniKS-UTF32-H",
    "UniKS-UTF32-V",
    "UniKS-UTF8-H",
    "UniKS-UTF8-V",
    "UniManga-UTF16-H",
    "UniManga-UTF16-V",
    "UniManga-UTF32-H",
    "UniManga-UTF32-V",
    "UniManga-UTF8-H",
    "UniManga-UTF8-V",
    "V",
    "WP-Symbol",
];

pub(super) fn find(name: &[u8]) -> Option<EncodingCMap> {
    let i = BUNDLED
        .binary_search_by(|b| b.name.as_bytes().cmp(name))
        .ok()?;
    let bundled = &BUNDLED[i];
    Some(bundled.cmap.get_or_init(|| read(bundled)).clone())
}

pub(super) fn inflate(data: &[u8]) -> Vec<u8> {
    let mut text = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut text)
        .expect("a bundled CMap is a whole zlib stream");
    text
}

fn read(bundled: &Bundled) -> EncodingCMap {
    let Parsed {
        mut cmap, use_cmap, ..
    } = EncodingCMap::parse(&inflate(bundled.data));
    Arc::make_mut(&mut cmap.layers[0]).ascii_codes = ascii_codes(bundled.name);
    if let Some(parent) = use_cmap.as_deref().and_then(named_cmap) {
        cmap.use_cmap(parent);
    }
    cmap
}

fn ascii_codes(name: &str) -> &'static [RangeInclusive<u8>] {
    match name {
        "Hiragana" | "Katakana" | "WP-Symbol" => &[],
        "Hankaku" => const { &[b' '..=b'_', b'a'..=b'~'] },
        "83pv-RKSJ-H" | "90pv-RKSJ-H" => const { &[b' '..=b'[', b']'..=b'~'] },
        _ => const { &[b' '..=b'~'] },
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn every_cmap_beside_the_source_is_bundled_and_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("cmaps/adobe");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| {
                let name = e.unwrap().file_name().into_string().unwrap();
                name.strip_suffix(".z").map(str::to_string)
            })
            .collect();
        files.sort();
        let names: Vec<&str> = BUNDLED.iter().map(|b| b.name).collect();
        assert_eq!(names, files);

        for bundled in &BUNDLED {
            let cmap = find(bundled.name.as_bytes()).unwrap();
            assert!(!cmap.codespace.is_empty(), "{}: codespace", bundled.name);
            let text = String::from_utf8(inflate(bundled.data)).unwrap();
            assert_eq!(
                (cmap.layers[0].cids.0.len(), cmap.layers[0].notdefs.0.len()),
                (
                    declared_mappings(&text, "cid"),
                    declared_mappings(&text, "notdef")
                ),
                "{}: mappings",
                bundled.name
            );
        }
    }

    fn declared_mappings(text: &str, kind: &str) -> usize {
        let blocks = [format!("begin{kind}range"), format!("begin{kind}char")];
        let words: Vec<&str> = text.split_whitespace().collect();
        words
            .windows(2)
            .filter(|w| blocks.iter().any(|b| b == w[1]))
            .map(|w| w[0].parse::<usize>().unwrap())
            .sum()
    }

    #[test]
    fn the_built_in_identity_cmaps_map_as_adobes_do() {
        let every_code: Vec<u8> = (0..=0xFFFFu16).flat_map(u16::to_be_bytes).collect();
        for (name, wmode) in [(b"Identity-H", 0), (b"Identity-V", 1)] {
            let (adobe, built_in) = (find(name).unwrap(), EncodingCMap::identity(wmode));
            assert_eq!(adobe.wmode(), wmode);
            assert_eq!(adobe.codespace, built_in.codespace);
            assert!(adobe.decode(&every_code) == built_in.decode(&every_code));
        }
    }

    #[test]
    fn a_cmap_is_parsed_once_also_as_the_parent_of_another() {
        let (first, second) = (find(b"UniJIS-UCS2-H"), find(b"UniJIS-UCS2-H"));
        let (first, second) = (first.unwrap(), second.unwrap());
        assert!(Arc::ptr_eq(&first.layers[0], &second.layers[0]));
        let vertical = find(b"UniJIS-UCS2-V").unwrap();
        assert!(Arc::ptr_eq(&first.layers[0], &vertical.layers[1]));
    }
}

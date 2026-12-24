//! The bundled URW base-14 font programs a font with no embedded program is
//! drawn with (`base14-fonts`).

use std::sync::Arc;

use justpdf_core::font::FontProgramData;

/// The bare CFF program standing in for the Standard 14 font `name`, as
/// `justpdf_core::font::recovery::find_substitute` names it, built once per
/// process.
#[cfg(feature = "base14-fonts")]
pub fn base14_program(name: &[u8]) -> Option<Arc<FontProgramData>> {
    macro_rules! urw {
        ($file:literal) => {{
            static PROGRAM: std::sync::OnceLock<Arc<FontProgramData>> = std::sync::OnceLock::new();
            PROGRAM
                .get_or_init(|| {
                    Arc::new(FontProgramData::new(
                        &include_bytes!(concat!("../fonts/urw/", $file))[..],
                    ))
                })
                .clone()
        }};
    }
    Some(match name {
        b"Helvetica" => urw!("NimbusSans-Regular.cff"),
        b"Helvetica-Bold" => urw!("NimbusSans-Bold.cff"),
        b"Helvetica-Oblique" => urw!("NimbusSans-Italic.cff"),
        b"Helvetica-BoldOblique" => urw!("NimbusSans-BoldItalic.cff"),
        b"Times-Roman" => urw!("NimbusRoman-Regular.cff"),
        b"Times-Bold" => urw!("NimbusRoman-Bold.cff"),
        b"Times-Italic" => urw!("NimbusRoman-Italic.cff"),
        b"Times-BoldItalic" => urw!("NimbusRoman-BoldItalic.cff"),
        b"Courier" => urw!("NimbusMonoPS-Regular.cff"),
        b"Courier-Bold" => urw!("NimbusMonoPS-Bold.cff"),
        b"Courier-Oblique" => urw!("NimbusMonoPS-Italic.cff"),
        b"Courier-BoldOblique" => urw!("NimbusMonoPS-BoldItalic.cff"),
        b"Symbol" => urw!("StandardSymbolsPS.cff"),
        b"ZapfDingbats" => urw!("Dingbats.cff"),
        _ => return None,
    })
}

/// No substitutes without `base14-fonts`.
#[cfg(not(feature = "base14-fonts"))]
pub fn base14_program(_name: &[u8]) -> Option<Arc<FontProgramData>> {
    None
}

#[cfg(all(test, feature = "base14-fonts"))]
mod tests {
    use super::*;
    use justpdf_core::font::{Encoding, cff_simple_glyph, parse_font_info, standard14_widths};
    use justpdf_core::object::{PdfDict, PdfObject};
    use justpdf_core::ttf_parser::{GlyphId, cff};

    #[test]
    fn standard14_widths_are_the_substitutes_advances() {
        for name in [
            "Courier",
            "Courier-Bold",
            "Courier-Oblique",
            "Courier-BoldOblique",
            "Helvetica",
            "Helvetica-Bold",
            "Helvetica-Oblique",
            "Helvetica-BoldOblique",
            "Times-Roman",
            "Times-Bold",
            "Times-Italic",
            "Times-BoldItalic",
            "Symbol",
            "ZapfDingbats",
        ] {
            let program = base14_program(name.as_bytes()).unwrap();
            let table = cff::Table::parse(&program.data).unwrap();
            let base = match name {
                "Symbol" | "ZapfDingbats" => None,
                _ => Some(Encoding::WinAnsiEncoding),
            };
            let widths = standard14_widths(name.as_bytes());
            let mut compared = 0;
            for code in 0..=255u8 {
                // `apple` in the substitute, no glyph in the AFM.
                if (name, code) == ("Symbol", 0x80) {
                    continue;
                }
                let Some(gid) = cff_simple_glyph(&table, code, base, &[]).filter(|g| g.0 != 0)
                else {
                    continue;
                };
                let advance = f64::from(table.glyph_width(gid).unwrap());
                assert_eq!(widths[usize::from(code)], advance, "{name} {code:#04X}");
                compared += 1;
            }
            assert!(compared > 180, "{name}: {compared} codes compared");
        }
    }

    /// The glyphs the substitute draws at another advance than their AFM width.
    fn differs_from_the_afm(font: &str, glyph: &str) -> bool {
        match font.split('-').next() {
            Some("Helvetica") => matches!(glyph, "fraction" | "summation"),
            Some("Times") => {
                matches!(
                    glyph,
                    "summation"
                        | "lessequal"
                        | "greaterequal"
                        | "notequal"
                        | "radical"
                        | "Delta"
                        | "partialdiff"
                        | "dcaron"
                        | "lcaron"
                        | "tcaron"
                ) || (font, glyph) == ("Times-Italic", "Lcaron")
            }
            _ => false,
        }
    }

    #[test]
    fn a_glyph_differences_name_advances_as_the_substitute_draws_it() {
        for (name, count) in [
            ("Courier", 653),
            ("Helvetica", 651),
            ("Helvetica-Bold", 651),
            ("Helvetica-Oblique", 651),
            ("Helvetica-BoldOblique", 651),
            ("Times-Roman", 643),
            ("Times-Bold", 643),
            ("Times-Italic", 642),
            ("Times-BoldItalic", 643),
            ("Symbol", 190),
            ("ZapfDingbats", 202),
        ] {
            let program = base14_program(name.as_bytes()).unwrap();
            let table = cff::Table::parse(&program.data).unwrap();
            let mut compared = 0;
            for gid in (1..table.number_of_glyphs()).map(GlyphId) {
                let glyph = table.glyph_name(gid).unwrap();
                if differs_from_the_afm(name, glyph) {
                    continue;
                }
                let mut encoding = PdfDict::new();
                encoding.insert(
                    b"Differences".to_vec(),
                    PdfObject::Array(vec![
                        PdfObject::Integer(65),
                        PdfObject::Name(glyph.as_bytes().to_vec()),
                    ]),
                );
                let mut font = PdfDict::new();
                font.insert(
                    b"BaseFont".to_vec(),
                    PdfObject::Name(name.as_bytes().to_vec()),
                );
                font.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
                let advance = f64::from(table.glyph_width(gid).unwrap());
                let width = parse_font_info(&font).widths.get_width(65);
                assert_eq!(width, advance, "{name} {glyph}");
                compared += 1;
            }
            assert_eq!(compared, count, "{name}");
        }
    }
}

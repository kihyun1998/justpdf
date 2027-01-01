use std::collections::BTreeMap;
use std::fmt;

/// A reference to an indirect PDF object: `N M R`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IndirectRef {
    pub obj_num: u32,
    pub gen_num: u16,
}

impl IndirectRef {
    pub(crate) const NONE: Self = Self {
        obj_num: 0,
        gen_num: 0,
    };
}

impl fmt::Display for IndirectRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} R", self.obj_num, self.gen_num)
    }
}

/// An ordered dictionary of PDF objects, keyed by name bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfDict(BTreeMap<Vec<u8>, PdfObject>);

impl PdfDict {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn get(&self, key: &[u8]) -> Option<&PdfObject> {
        self.0.get(key)
    }

    pub fn insert(&mut self, key: Vec<u8>, value: PdfObject) {
        self.0.insert(key, value);
    }

    pub fn remove(&mut self, key: &[u8]) -> Option<PdfObject> {
        self.0.remove(key)
    }

    pub fn contains_key(&self, key: &[u8]) -> bool {
        self.0.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &PdfObject)> {
        self.0.iter()
    }

    pub fn keys(&self) -> impl Iterator<Item = &Vec<u8>> {
        self.0.keys()
    }

    pub(crate) fn get_mut(&mut self, key: &[u8]) -> Option<&mut PdfObject> {
        self.0.get_mut(key)
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&[u8], &mut PdfObject) -> bool) {
        self.0.retain(|key, value| keep(key, value));
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut PdfObject> {
        self.0.values_mut()
    }

    /// Get a value as i64, as [`PdfObject::as_i64`] reads it.
    pub fn get_i64(&self, key: &[u8]) -> Option<i64> {
        self.get(key)?.as_i64()
    }

    /// Get a value as a name (byte slice), returning None if not a name.
    pub fn get_name(&self, key: &[u8]) -> Option<&[u8]> {
        match self.get(key) {
            Some(PdfObject::Name(v)) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Get a value as array ref.
    pub fn get_array(&self, key: &[u8]) -> Option<&[PdfObject]> {
        match self.get(key) {
            Some(PdfObject::Array(v)) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Get a value as dict ref.
    pub fn get_dict(&self, key: &[u8]) -> Option<&PdfDict> {
        match self.get(key) {
            Some(PdfObject::Dict(d)) => Some(d),
            _ => None,
        }
    }

    /// Get a value as an indirect reference.
    pub fn get_ref(&self, key: &[u8]) -> Option<&IndirectRef> {
        match self.get(key) {
            Some(PdfObject::Reference(r)) => Some(r),
            _ => None,
        }
    }

    /// Get a value as a string (byte slice), returning None if not a string.
    pub fn get_string(&self, key: &[u8]) -> Option<&[u8]> {
        match self.get(key) {
            Some(PdfObject::String(v)) => Some(v.as_slice()),
            _ => None,
        }
    }

    /// Get a value as bool, returning None if not a boolean.
    pub fn get_bool(&self, key: &[u8]) -> Option<bool> {
        match self.get(key) {
            Some(PdfObject::Bool(v)) => Some(*v),
            _ => None,
        }
    }

    /// Get a value as f64, returning None if not numeric.
    pub fn get_f64(&self, key: &[u8]) -> Option<f64> {
        match self.get(key) {
            Some(PdfObject::Integer(v)) => Some(*v as f64),
            Some(PdfObject::Real(v)) => Some(*v),
            _ => None,
        }
    }
}

impl Default for PdfDict {
    fn default() -> Self {
        Self::new()
    }
}

/// A PDF object value.
#[derive(Debug, Clone, PartialEq)]
pub enum PdfObject {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    /// Name object (without leading `/`). Stored as raw bytes.
    Name(Vec<u8>),
    /// String object (literal or hex). Stored as raw bytes.
    String(Vec<u8>),
    /// Array of PDF objects.
    Array(Vec<PdfObject>),
    /// Dictionary of PDF objects.
    Dict(PdfDict),
    /// Stream: a dictionary plus raw (still-encoded) data.
    Stream {
        dict: PdfDict,
        data: Vec<u8>,
    },
    /// Indirect reference: `N M R`.
    Reference(IndirectRef),
}

impl PdfObject {
    // --- Type checking ---

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn is_bool(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    pub fn is_integer(&self) -> bool {
        matches!(self, Self::Integer(_))
    }

    pub fn is_real(&self) -> bool {
        matches!(self, Self::Real(_))
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Self::Integer(_) | Self::Real(_))
    }

    pub fn is_name(&self) -> bool {
        matches!(self, Self::Name(_))
    }

    pub fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    pub fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    pub fn is_dict(&self) -> bool {
        matches!(self, Self::Dict(_))
    }

    pub fn is_stream(&self) -> bool {
        matches!(self, Self::Stream { .. })
    }

    pub fn is_reference(&self) -> bool {
        matches!(self, Self::Reference(_))
    }

    // --- Accessors ---

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    /// The value as an integer. A finite real is rounded to the nearest
    /// integer, a half up, and one outside `i64` gives the nearest `i64`.
    /// `None` for NaN, an infinity or anything that is not a number.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            Self::Real(v) => rounded(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(v) => Some(*v),
            Self::Integer(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_name(&self) -> Option<&[u8]> {
        match self {
            Self::Name(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&[u8]> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[PdfObject]> {
        match self {
            Self::Array(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&PdfDict> {
        match self {
            Self::Dict(d) => Some(d),
            _ => None,
        }
    }

    pub fn as_reference(&self) -> Option<&IndirectRef> {
        match self {
            Self::Reference(r) => Some(r),
            _ => None,
        }
    }

    pub fn as_stream(&self) -> Option<(&PdfDict, &[u8])> {
        match self {
            Self::Stream { dict, data } => Some((dict, data)),
            _ => None,
        }
    }

    /// Get type name for display purposes.
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "Null",
            Self::Bool(_) => "Bool",
            Self::Integer(_) => "Integer",
            Self::Real(_) => "Real",
            Self::Name(_) => "Name",
            Self::String(_) => "String",
            Self::Array(_) => "Array",
            Self::Dict(_) => "Dict",
            Self::Stream { .. } => "Stream",
            Self::Reference(_) => "Reference",
        }
    }
}

impl fmt::Display for PdfObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => write!(f, "null"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::Integer(v) => write!(f, "{v}"),
            Self::Real(v) => write_real(f, *v),
            Self::Name(v) => write_name(f, v),
            Self::String(v) => write_string(f, v),
            Self::Array(v) => {
                write!(f, "[")?;
                for (i, item) in v.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
            Self::Dict(d) => {
                write!(f, "<< ")?;
                for (key, val) in d.iter() {
                    write_name(f, key)?;
                    write!(f, " {val} ")?;
                }
                write!(f, ">>")
            }
            Self::Stream { dict, data } => {
                write!(f, "<stream dict={dict:?} len={}>", data.len())
            }
            Self::Reference(r) => write!(f, "{r}"),
        }
    }
}

pub(crate) fn rounded(real: f64) -> Option<i64> {
    real.is_finite().then(|| (real + 0.5).floor() as i64)
}

/// Write a real number as PDF syntax: always with a decimal point; NaN as 0,
/// ±Inf as ±f32::MAX.
pub(crate) fn write_real(w: &mut impl fmt::Write, v: f64) -> fmt::Result {
    let text = finite(v).to_string();
    if text.contains('.') {
        w.write_str(&text)
    } else {
        write!(w, "{text}.0")
    }
}

/// `v` with NaN as 0 and ±Inf as ±f32::MAX.
fn finite(v: f64) -> f64 {
    if v.is_nan() {
        0.0
    } else if v.is_infinite() {
        f64::from(f32::MAX).copysign(v)
    } else {
        v
    }
}

/// A number in generated content: an integer value within the 32-bit range as
/// an integer, any other value as a real; NaN as 0, ±Inf as ±f32::MAX.
pub(crate) struct Number(pub(crate) f64);

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v = finite(self.0);
        if v.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&v) {
            write!(f, "{}", v as i32)
        } else {
            write_real(f, v)
        }
    }
}

/// Write a name as PDF syntax, with its leading `/`.
pub(crate) fn write_name(w: &mut impl fmt::Write, name: &[u8]) -> fmt::Result {
    w.write_char('/')?;
    for &byte in name {
        // PDF spec: Name objects must escape delimiters, whitespace,
        // and '#' using #XX hex notation
        if byte == b'#'
            || byte == b'/'
            || byte == b'('
            || byte == b')'
            || byte == b'<'
            || byte == b'>'
            || byte == b'['
            || byte == b']'
            || byte == b'{'
            || byte == b'}'
            || byte == b'%'
            || byte <= b' '
            || byte >= 127
        {
            write!(w, "#{:02X}", byte)?;
        } else {
            w.write_char(byte as char)?;
        }
    }
    Ok(())
}

/// Write a string as PDF syntax, with its delimiters: literal `(…)` or hex `<…>`.
pub(crate) fn write_string(w: &mut impl fmt::Write, v: &[u8]) -> fmt::Result {
    // Use a literal string with proper escaping only when every
    // byte is safely representable there: printable ASCII or one of
    // tab/newline/carriage-return (written as `\r`). Anything else
    // (control bytes, and crucially bytes >= 0x7F) must use hex —
    // otherwise the literal path's `b as char` would UTF-8-encode
    // high bytes into multiple bytes and corrupt binary strings
    // like /O and /U.
    let needs_hex = v
        .iter()
        .any(|&b| !(b == b'\n' || b == b'\r' || b == b'\t' || (0x20..=0x7E).contains(&b)));
    if needs_hex {
        w.write_char('<')?;
        for b in v {
            write!(w, "{b:02X}")?;
        }
        w.write_char('>')
    } else {
        w.write_char('(')?;
        for &b in v {
            match b {
                b'(' => w.write_str("\\(")?,
                b')' => w.write_str("\\)")?,
                b'\\' => w.write_str("\\\\")?,
                b'\r' => w.write_str("\\r")?,
                _ => w.write_char(b as char)?,
            }
        }
        w.write_char(')')
    }
}

/// A string as PDF syntax, with its delimiters.
pub(crate) fn string_syntax(v: &[u8]) -> String {
    let mut out = String::new();
    let _ = write_string(&mut out, v);
    out
}

/// A name as PDF syntax, with its leading `/`.
pub(crate) fn name_syntax(name: &[u8]) -> String {
    let mut out = String::new();
    let _ = write_name(&mut out, name);
    out
}

/// A real number as PDF syntax.
pub(crate) fn real_syntax(v: f64) -> String {
    let mut out = String::new();
    let _ = write_real(&mut out, v);
    out
}

/// A `fmt::Write` sink that appends to a byte buffer.
pub(crate) struct ByteSink<'a>(pub(crate) &'a mut Vec<u8>);

impl fmt::Write for ByteSink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_number_writes_integer_values_as_integers() {
        let written = |v: f64| Number(v).to_string();
        assert_eq!(written(612.0), "612");
        assert_eq!(written(-0.0), "0");
        assert_eq!(written(0.5), "0.5");
        assert_eq!(written(-12.25), "-12.25");
        assert_eq!(written(2147483647.0), "2147483647");
        assert_eq!(written(-2147483647.0), "-2147483647");
        assert_eq!(written(2147483648.0), "2147483648.0");
        assert_eq!(written(1e20), "100000000000000000000.0");
        assert_eq!(written(f64::NAN), "0");
        assert_eq!(
            written(f64::INFINITY),
            "340282346638528860000000000000000000000.0"
        );
        assert_eq!(
            written(f64::NEG_INFINITY),
            "-340282346638528860000000000000000000000.0"
        );
    }

    #[test]
    fn test_indirect_ref_display() {
        let r = IndirectRef {
            obj_num: 10,
            gen_num: 0,
        };
        assert_eq!(r.to_string(), "10 0 R");
    }

    #[test]
    fn test_pdf_dict_basic() {
        let mut d = PdfDict::new();
        d.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
        d.insert(b"Count".to_vec(), PdfObject::Integer(5));

        assert_eq!(d.len(), 2);
        assert_eq!(d.get_name(b"Type"), Some(b"Catalog".as_slice()));
        assert_eq!(d.get_i64(b"Count"), Some(5));
        assert!(d.get(b"Missing").is_none());
    }

    #[test]
    fn an_integer_is_read_from_an_integer_or_a_real_rounded_half_up() {
        for (value, expected) in [
            (PdfObject::Integer(4), Some(4)),
            (PdfObject::Integer(i64::MAX), Some(i64::MAX)),
            (PdfObject::Real(4.0), Some(4)),
            (PdfObject::Real(3.5), Some(4)),
            (PdfObject::Real(3.4), Some(3)),
            (PdfObject::Real(-0.5), Some(0)),
            (PdfObject::Real(-0.6), Some(-1)),
            (PdfObject::Real(1e20), Some(i64::MAX)),
            (PdfObject::Real(-1e20), Some(i64::MIN)),
            (PdfObject::Real(f64::NAN), None),
            (PdfObject::Real(f64::INFINITY), None),
            (PdfObject::Real(f64::NEG_INFINITY), None),
            (PdfObject::Name(b"4".to_vec()), None),
        ] {
            let mut d = PdfDict::new();
            d.insert(b"N".to_vec(), value.clone());
            assert_eq!(value.as_i64(), expected, "{value:?}");
            assert_eq!(d.get_i64(b"N"), expected, "/N {value:?}");
        }
        assert_eq!(PdfDict::new().get_i64(b"N"), None);
    }

    #[test]
    fn test_object_accessors() {
        assert_eq!(PdfObject::Bool(true).as_bool(), Some(true));
        assert_eq!(PdfObject::Integer(42).as_i64(), Some(42));
        assert_eq!(PdfObject::Integer(42).as_f64(), Some(42.0));
        assert_eq!(PdfObject::Real(3.15).as_f64(), Some(3.15));
        assert_eq!(
            PdfObject::Name(b"Test".to_vec()).as_name(),
            Some(b"Test".as_slice())
        );
        assert_eq!(PdfObject::Null.as_bool(), None);
    }

    #[test]
    fn test_object_type_checks() {
        assert!(PdfObject::Null.is_null());
        assert!(PdfObject::Bool(true).is_bool());
        assert!(PdfObject::Integer(1).is_integer());
        assert!(PdfObject::Integer(1).is_number());
        assert!(PdfObject::Real(1.0).is_number());
        assert!(!PdfObject::Null.is_number());
    }

    #[test]
    fn test_object_display() {
        assert_eq!(PdfObject::Null.to_string(), "null");
        assert_eq!(PdfObject::Integer(42).to_string(), "42");
        assert_eq!(PdfObject::Name(b"Type".to_vec()).to_string(), "/Type");
        assert_eq!(PdfObject::String(b"Hello".to_vec()).to_string(), "(Hello)");
    }

    // ── Name escape tests ───────────────────────────────────────────

    #[test]
    fn test_name_display_with_space() {
        // Font names like "Pretendard Black" must escape the space
        let name = PdfObject::Name(b"Pretendard Black".to_vec());
        let s = name.to_string();
        assert_eq!(s, "/Pretendard#20Black");
        assert!(!s.contains(' '), "Name must not contain raw spaces");
    }

    #[test]
    fn test_name_display_with_hash() {
        let name = PdfObject::Name(b"Font#1".to_vec());
        assert_eq!(name.to_string(), "/Font#231");
    }

    #[test]
    fn test_name_display_with_delimiters() {
        let name = PdfObject::Name(b"A(B)C".to_vec());
        let s = name.to_string();
        assert!(s.contains("#28"), "( should be escaped to #28");
        assert!(s.contains("#29"), ") should be escaped to #29");
    }

    #[test]
    fn test_name_display_with_non_ascii() {
        let name = PdfObject::Name(vec![0xC0, 0xAF]); // non-ASCII bytes
        let s = name.to_string();
        assert!(s.contains("#C0"));
        assert!(s.contains("#AF"));
    }

    #[test]
    fn test_name_display_simple_no_escape() {
        // Normal names should not be escaped
        let name = PdfObject::Name(b"BaseFont".to_vec());
        assert_eq!(name.to_string(), "/BaseFont");
    }

    #[test]
    fn test_name_display_with_slash() {
        let name = PdfObject::Name(b"A/B".to_vec());
        assert_eq!(name.to_string(), "/A#2FB");
    }

    #[test]
    fn test_name_display_with_percent() {
        let name = PdfObject::Name(b"50%".to_vec());
        assert_eq!(name.to_string(), "/50#25");
    }

    // ── String escape tests ─────────────────────────────────────────

    #[test]
    fn test_string_display_with_parens() {
        let s = PdfObject::String(b"hello(world)".to_vec());
        let display = s.to_string();
        assert!(
            display.contains("\\(") && display.contains("\\)"),
            "Parentheses must be escaped: {}",
            display
        );
    }

    #[test]
    fn test_string_display_with_backslash() {
        let s = PdfObject::String(b"path\\to".to_vec());
        let display = s.to_string();
        assert!(
            display.contains("\\\\"),
            "Backslash must be escaped: {}",
            display
        );
    }

    #[test]
    fn test_string_display_binary_uses_hex() {
        // Binary data with null bytes should use hex encoding
        let s = PdfObject::String(vec![0x00, 0xFF, 0x42]);
        let display = s.to_string();
        assert!(
            display.starts_with('<') && display.ends_with('>'),
            "Binary strings should use hex: {}",
            display
        );
        assert_eq!(display, "<00FF42>");
    }

    #[test]
    fn test_string_display_normal_ascii() {
        let s = PdfObject::String(b"Normal text".to_vec());
        assert_eq!(s.to_string(), "(Normal text)");
    }

    #[test]
    fn test_string_display_high_byte_uses_hex() {
        // High bytes (>= 0x7F) must use hex. The literal path's `b as char`
        // would UTF-8-encode them into multiple bytes and corrupt the string
        // (this broke binary /O and /U entries, blocking decryption).
        let s = PdfObject::String(vec![b'A', 0xE9, b'B']);
        assert_eq!(s.to_string(), "<41E942>");
    }

    #[test]
    fn test_string_display_escapes_carriage_return() {
        let s = PdfObject::String(b"a\rb\nc".to_vec());
        assert_eq!(s.to_string(), "(a\\rb\nc)");
    }

    #[test]
    fn test_string_display_high_byte_only() {
        let s = PdfObject::String(vec![0xFF, 0x80]);
        assert_eq!(s.to_string(), "<FF80>");
    }

    // ── Dict display with special name keys ─────────────────────────

    #[test]
    fn test_dict_display_key_with_space() {
        let mut d = PdfDict::new();
        d.insert(
            b"Base Font".to_vec(),
            PdfObject::Name(b"Helvetica".to_vec()),
        );
        let s = format!("{}", PdfObject::Dict(d));
        assert!(
            s.contains("/Base#20Font"),
            "Dict key with space must be escaped: {}",
            s
        );
    }

    #[test]
    fn test_object_clone_eq() {
        let obj = PdfObject::Array(vec![PdfObject::Integer(1), PdfObject::Integer(2)]);
        let cloned = obj.clone();
        assert_eq!(obj, cloned);
    }
}

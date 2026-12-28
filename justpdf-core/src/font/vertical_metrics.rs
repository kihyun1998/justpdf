use crate::object::{PdfDict, PdfObject};

/// A CID font's metrics for vertical writing (ISO 32000-1 §9.7.4.3): `/W2`
/// in both forms and `/DW2`.
#[derive(Debug, Clone, PartialEq)]
pub struct VerticalMetrics {
    default_v_y: f64,
    default_w1y: f64,
    entries: Vec<Entry>,
}

/// One glyph's metrics for vertical writing, in 1/1000 text space units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VerticalMetric {
    /// Vertical displacement to the next glyph; negative is down.
    pub w1y: f64,
    /// Horizontal component of the position vector, which goes from the
    /// glyph's origin to the point vertical writing places it by.
    pub v_x: f64,
    /// Vertical component of the position vector.
    pub v_y: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Range {
        first: u32,
        last: u32,
        metric: VerticalMetric,
    },
    List {
        first: u32,
        metrics: Vec<VerticalMetric>,
    },
}

impl VerticalMetrics {
    /// The metrics the CID font dictionary `cid_font` gives. Without a `/DW2`
    /// array the default is `[880 −1000]`; a value of `/DW2` or `/W2` that is
    /// missing or not a number is 0. A reference is not a number;
    /// [`resolve_font_entries`](super::resolve_font_entries) resolves them
    /// beforehand.
    pub fn parse(cid_font: &PdfDict) -> Self {
        let (default_v_y, default_w1y) = cid_font
            .get_array(b"DW2")
            .map_or((880.0, -1000.0), |dw2| (number(dw2, 0), number(dw2, 1)));
        Self {
            default_v_y,
            default_w1y,
            entries: parse_entries(cid_font.get_array(b"W2").unwrap_or(&[])),
        }
    }

    /// The metrics of the glyph `cid`, whose horizontal width is `w0`.
    pub fn get(&self, cid: u32, w0: f64) -> VerticalMetric {
        self.entries
            .iter()
            .find_map(|entry| entry.get(cid))
            .unwrap_or(VerticalMetric {
                w1y: self.default_w1y,
                v_x: w0 / 2.0,
                v_y: self.default_v_y,
            })
    }
}

impl Entry {
    fn get(&self, cid: u32) -> Option<VerticalMetric> {
        match self {
            Self::Range {
                first,
                last,
                metric,
            } => (*first..=*last).contains(&cid).then_some(*metric),
            Self::List { first, metrics } => {
                metrics.get(cid.checked_sub(*first)? as usize).copied()
            }
        }
    }
}

fn parse_entries(w2: &[PdfObject]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut rest = w2;
    while let [first, second, tail @ ..] = rest {
        let first = cid(first);
        if let PdfObject::Array(list) = second {
            let metrics = list.chunks(3).map(metric).collect();
            entries.push(Entry::List { first, metrics });
            rest = tail;
        } else {
            let (numbers, tail) = tail.split_at(tail.len().min(3));
            entries.push(Entry::Range {
                first,
                last: cid(second),
                metric: metric(numbers),
            });
            rest = tail;
        }
    }
    entries
}

fn metric(numbers: &[PdfObject]) -> VerticalMetric {
    VerticalMetric {
        w1y: number(numbers, 0),
        v_x: number(numbers, 1),
        v_y: number(numbers, 2),
    }
}

fn number(array: &[PdfObject], index: usize) -> f64 {
    array.get(index).and_then(PdfObject::as_f64).unwrap_or(0.0)
}

fn cid(object: &PdfObject) -> u32 {
    object.as_i64().unwrap_or(0).clamp(0, i64::from(u32::MAX)) as u32
}

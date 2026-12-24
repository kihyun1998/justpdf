use std::ops::Range;

use super::{TextLine, TextWord, build_line};

const GUTTER_EM: f64 = 0.9;
const MIN_COLUMN_EM: f64 = 10.0;
const MIN_WORDS: usize = 3;
const MIN_WORDS_WITH_LETTERS: f64 = 0.6;
const MIN_FILL: f64 = 0.8;
const MAX_INDENT_EM: f64 = 1.5;
const MIN_BODY_LINES: usize = 5;
const MIN_BODY_SHARE: f64 = 0.4;
const SET_APART_EM: f64 = 2.0;
const LEFT_OF_PIECE_EM: f64 = 0.4;
const CANDIDATE_STEP_EM: f64 = 0.1;
const MAX_CANDIDATES: usize = 32;
const MAX_DEPTH: usize = 12;

pub(super) struct ColumnLines {
    pub lines: Vec<TextLine>,
    pub parts: Vec<Part>,
}

pub(super) struct Part {
    pub lines: Vec<usize>,
    pub is_column: bool,
}

struct Piece {
    words: Range<usize>,
    start: f64,
    end: f64,
    font_size: f64,
    reads_as_text: bool,
}

#[derive(Clone)]
struct Row<'a> {
    line: usize,
    y: f64,
    pieces: &'a [Piece],
}

struct RowsOfPart<'a> {
    rows: Vec<Row<'a>>,
    is_column: bool,
}

struct Stretch<'a> {
    rows: Range<usize>,
    left: Vec<Row<'a>>,
    right: Vec<Row<'a>>,
}

pub(super) fn split_at_gutters(lines: &[&TextLine]) -> Option<ColumnLines> {
    let pieces: Vec<Vec<Piece>> = lines.iter().map(|l| pieces_of(&l.words)).collect();
    let rows: Vec<Row> = (0..)
        .zip(lines.iter().zip(&pieces))
        .map(|(line, (l, pieces))| Row {
            line,
            y: l.y,
            pieces,
        })
        .collect();
    let mut parts = Vec::new();
    read_rows(&rows, 0, false, &mut parts);
    if parts.len() < 2 {
        return None;
    }

    let mut placed: Vec<(usize, &Row)> = parts
        .iter()
        .enumerate()
        .flat_map(|(i, part)| part.rows.iter().map(move |row| (i, row)))
        .collect();
    placed.sort_by_key(|(_, row)| (row.line, row.pieces.first().map(|p| p.words.start)));

    let mut split = Vec::with_capacity(placed.len());
    let mut lines_of_parts = vec![Vec::new(); parts.len()];
    for (part, row) in placed {
        lines_of_parts[part].push(split.len());
        let words = row.pieces.iter().flat_map(|p| p.words.clone());
        split.push(build_line(
            words.map(|i| lines[row.line].words[i].clone()).collect(),
        ));
    }
    Some(ColumnLines {
        lines: split,
        parts: lines_of_parts
            .into_iter()
            .zip(&parts)
            .map(|(lines, part)| Part {
                lines,
                is_column: part.is_column,
            })
            .collect(),
    })
}

fn pieces_of(words: &[TextWord]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut first = 0;
    let mut end = f64::NEG_INFINITY;
    for (i, word) in words.iter().enumerate() {
        if i > first && word.x - end > GUTTER_EM * word.font_size {
            pieces.push(piece(words, first..i, end));
            first = i;
            end = f64::NEG_INFINITY;
        }
        end = end.max(word.x + word.width);
    }
    if first < words.len() {
        pieces.push(piece(words, first..words.len(), end));
    }
    pieces
}

fn piece(line: &[TextWord], range: Range<usize>, end: f64) -> Piece {
    let words = &line[range.clone()];
    let with_letters = words
        .iter()
        .filter(|w| w.text.chars().any(char::is_alphabetic))
        .count();
    let word_count: usize = words
        .iter()
        .map(|w| {
            let unspaced = w.text.chars().filter(|&c| is_written_without_spaces(c));
            unspaced.count().max(1)
        })
        .sum();
    Piece {
        start: words[0].x,
        end,
        font_size: words[0].font_size,
        reads_as_text: word_count >= MIN_WORDS
            && with_letters as f64 >= MIN_WORDS_WITH_LETTERS * words.len() as f64,
        words: range,
    }
}

fn is_written_without_spaces(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

fn read_rows<'a>(rows: &[Row<'a>], depth: usize, is_column: bool, parts: &mut Vec<RowsOfPart<'a>>) {
    if rows.is_empty() {
        return;
    }
    let stretches = if depth < MAX_DEPTH {
        find_gutter(rows)
    } else {
        Vec::new()
    };
    if stretches.is_empty() {
        parts.push(RowsOfPart {
            rows: rows.to_vec(),
            is_column,
        });
        return;
    }
    let mut next = 0;
    for stretch in stretches {
        read_rows(&rows[next..stretch.rows.start], depth + 1, is_column, parts);
        read_rows(&stretch.left, depth + 1, true, parts);
        read_rows(&stretch.right, depth + 1, true, parts);
        next = stretch.rows.end;
    }
    read_rows(&rows[next..], depth + 1, is_column, parts);
}

fn find_gutter<'a>(rows: &[Row<'a>]) -> Vec<Stretch<'a>> {
    let mut best = Vec::new();
    let mut best_size = (0, 0);
    for x in candidates(rows) {
        let mut size = (0, 0);
        let mut stretches = Vec::new();
        let mut next = 0;
        for uncrossed in rows.split(|row| is_crossed(row, x)) {
            let above = rows_set_apart(uncrossed.iter(), x);
            let below = rows_set_apart(uncrossed[above..].iter().rev(), x);
            let range = next + above..next + uncrossed.len() - below;
            next += uncrossed.len() + 1;
            let (left, right) = sides(&rows[range.clone()], x);
            if is_body_text(left.iter().filter_map(|row| row.pieces.last()))
                && is_body_text(right.iter().filter_map(|row| row.pieces.first()))
            {
                size = size.max((left.len().min(right.len()), left.len() + right.len()));
                stretches.push(Stretch {
                    rows: range,
                    left,
                    right,
                });
            }
        }
        if size > best_size {
            best_size = size;
            best = stretches;
        }
    }
    best
}

fn rows_set_apart<'r, 'a: 'r>(
    from_the_end: impl Iterator<Item = &'r Row<'a>> + Clone,
    x: f64,
) -> usize {
    let mut set_apart = 0;
    let mut in_table = false;
    let inward = from_the_end.clone().skip(1);
    for (count, (row, inner)) in (1..).zip(from_the_end.zip(inward)) {
        let (left, right) = row.pieces.split_at(first_right_of(x, row.pieces));
        match (left.last(), right.first()) {
            (Some(left), Some(right)) if left.reads_as_text && right.reads_as_text => break,
            (Some(_), Some(_)) => in_table = true,
            _ if in_table => break,
            _ => continue,
        }
        let em = row.pieces[0].font_size.max(inner.pieces[0].font_size);
        if (row.y - inner.y).abs() > SET_APART_EM * em {
            set_apart = count;
        }
    }
    set_apart
}

fn candidates(rows: &[Row]) -> Vec<f64> {
    let pieces = || rows.iter().flat_map(|row| row.pieces);
    let step = CANDIDATE_STEP_EM * percentile(pieces().map(|p| p.font_size), 0.5);
    let mut xs: Vec<f64> = pieces()
        .map(|p| ((p.start - LEFT_OF_PIECE_EM * p.font_size) / step).round() * step)
        .collect();
    xs.sort_by(f64::total_cmp);
    let mut counted: Vec<(usize, f64)> = xs
        .chunk_by(|a, b| a == b)
        .map(|c| (c.len(), c[0]))
        .collect();
    counted.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    counted.truncate(MAX_CANDIDATES);
    counted.into_iter().map(|(_, x)| x).collect()
}

fn is_crossed(row: &Row, x: f64) -> bool {
    row.pieces.iter().any(|p| p.start < x && x < p.end)
}

fn first_right_of(x: f64, pieces: &[Piece]) -> usize {
    pieces.partition_point(|p| p.start < x)
}

fn sides<'a>(rows: &[Row<'a>], x: f64) -> (Vec<Row<'a>>, Vec<Row<'a>>) {
    let mut sides = (Vec::new(), Vec::new());
    for &Row { line, y, pieces } in rows {
        let (left, right) = pieces.split_at(first_right_of(x, pieces));
        for (side, pieces) in [(&mut sides.0, left), (&mut sides.1, right)] {
            if !pieces.is_empty() {
                side.push(Row { line, y, pieces });
            }
        }
    }
    sides
}

fn is_body_text<'a>(pieces: impl Iterator<Item = &'a Piece> + Clone) -> bool {
    let em = percentile(pieces.clone().map(|p| p.font_size), 0.5);
    let edge = percentile(
        pieces.clone().filter(|p| p.reads_as_text).map(|p| p.start),
        0.25,
    );
    let full = percentile(pieces.clone().map(|p| p.end - p.start), 0.9);
    let body_lines = pieces
        .clone()
        .filter(|p| {
            p.reads_as_text
                && p.end - p.start >= MIN_FILL * full
                && (p.start - edge).abs() <= MAX_INDENT_EM * em
        })
        .count();
    full >= MIN_COLUMN_EM * em
        && body_lines >= MIN_BODY_LINES
        && body_lines as f64 >= MIN_BODY_SHARE * pieces.count() as f64
}

fn percentile(values: impl Iterator<Item = f64>, share: f64) -> f64 {
    let mut values: Vec<f64> = values.collect();
    if values.is_empty() {
        return f64::NAN;
    }
    let at = ((share * values.len() as f64) as usize).min(values.len() - 1);
    *values.select_nth_unstable_by(at, f64::total_cmp).1
}

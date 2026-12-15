//! Column layout: word wrapping, padding and multi-column rows measured in printer columns.
//!
//! Every function here works on *resolved* text (see `Encoder::layout_text`): fallbacks
//! such as `€ → EUR` are already applied, so what is measured is what is printed.

use crate::Align;
use crate::encoding::is_zero_width;
use crate::error::{Error, Result};

/// One cell of a [`Receipt::columns`](crate::Receipt::columns) row.
///
/// Widths are either fixed (`width(n)` printer columns) or proportional shares
/// (`weight(n)`, default weight 1) of the space left after fixed columns and the
/// single-space gaps between cells. Every proportional column gets at least one printer column. A row that cannot fit the
/// line (zero widths or weights, fixed widths plus gaps wider than the line) makes
/// [`Receipt::build`](crate::Receipt::build) return [`Error::InvalidLayout`].
///
/// ```
/// use appforge_escpos::Column;
///
/// let row = [
///     Column::left("Lángos (sajtos-tejfölös)").weight(3),
///     Column::right("2x").width(3),
///     Column::right("3 980 Ft").width(10),
/// ];
/// # let _ = row;
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub(crate) text: String,
    pub(crate) align: Align,
    pub(crate) width: Option<usize>,
    pub(crate) weight: usize,
}

impl Column {
    /// Cell with the given alignment and weight 1.
    #[must_use]
    pub fn new(text: impl Into<String>, align: Align) -> Self {
        Self {
            text: text.into(),
            align,
            width: None,
            weight: 1,
        }
    }

    /// Left-aligned cell.
    #[must_use]
    pub fn left(text: impl Into<String>) -> Self {
        Self::new(text, Align::Left)
    }

    /// Centered cell.
    #[must_use]
    pub fn center(text: impl Into<String>) -> Self {
        Self::new(text, Align::Center)
    }

    /// Right-aligned cell (prices, quantities).
    #[must_use]
    pub fn right(text: impl Into<String>) -> Self {
        Self::new(text, Align::Right)
    }

    /// Fixed width in printer columns (at least 1).
    #[must_use]
    pub fn width(mut self, columns: usize) -> Self {
        self.width = Some(columns);
        self
    }

    /// Proportional share of the remaining width (at least 1).
    #[must_use]
    pub fn weight(mut self, weight: usize) -> Self {
        self.weight = weight;
        self.width = None;
        self
    }

    /// The cell text with `text` replaced (used to substitute resolved glyphs).
    pub(crate) fn with_text(&self, text: String) -> Self {
        Self {
            text,
            align: self.align,
            width: self.width,
            weight: self.weight,
        }
    }
}

/// Splits `text` into grapheme-like clusters: a base character plus the zero-width
/// characters (combining marks, joiners, variation selectors) attached to it. A zero-width
/// joiner also attaches the following base character.
fn clusters(text: &str) -> Vec<&str> {
    split_clusters(text, true)
}

/// Like [`clusters`], but `join == false` does not glue characters across a zero-width
/// joiner: used to break a joined sequence that is wider than a whole line.
fn split_clusters(text: &str, join: bool) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None::<usize>;
    let mut join_next = false;
    for (i, ch) in text.char_indices() {
        let attach = is_zero_width(ch) || join_next;
        join_next = join && ch == '\u{200D}';
        match start {
            Some(_) if attach => {}
            Some(s) => {
                out.push(&text[s..i]);
                start = Some(i);
            }
            None => start = Some(i),
        }
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    out
}

/// Splits `text` into lines no wider than `width`, breaking at spaces where possible.
pub(crate) fn wrap(text: &str, width: usize, measure: &dyn Fn(&str) -> usize) -> Vec<String> {
    wrap_from(text, width, 0, measure)
}

/// Like [`wrap`], but the first line continues a printed line that already uses `start`
/// columns. The first returned line is that continuation (possibly empty, meaning the
/// text starts on a fresh line).
pub(crate) fn wrap_from(
    text: &str,
    width: usize,
    start: usize,
    measure: &dyn Fn(&str) -> usize,
) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for (index, paragraph) in text.split('\n').enumerate() {
        let offset = if index == 0 { start.min(width) } else { 0 };
        if offset.saturating_add(measure(paragraph)) <= width {
            lines.push(paragraph.to_owned());
            continue;
        }
        let lead_space = paragraph.starts_with(' ');
        let mut continuing = offset > 0;
        let mut line = String::new();
        let mut line_w = offset;
        for word in paragraph.split(' ').filter(|w| !w.is_empty()) {
            let word_w = measure(word);
            let sep = if line.is_empty() {
                usize::from(continuing && lead_space)
            } else {
                1
            };
            if line_w + sep + word_w <= width {
                line.extend(std::iter::repeat_n(' ', sep));
                line.push_str(word);
                line_w += sep + word_w;
                continue;
            }
            if !line.is_empty() || continuing {
                lines.push(std::mem::take(&mut line));
                line_w = 0;
                continuing = false;
            }
            if word_w <= width {
                line.push_str(word);
                line_w = word_w;
            } else {
                // Hard-break words longer than a whole line, never inside a cluster; a
                // joined (ZWJ) sequence wider than the line is broken at its joiners.
                for cluster in clusters(word) {
                    let parts = if measure(cluster) > width {
                        split_clusters(cluster, false)
                    } else {
                        vec![cluster]
                    };
                    for part in parts {
                        let cw = measure(part);
                        if line_w + cw > width && !line.is_empty() {
                            lines.push(std::mem::take(&mut line));
                            line_w = 0;
                        }
                        line.push_str(part);
                        line_w += cw;
                    }
                }
            }
        }
        lines.push(line);
    }
    lines
}

/// Pads `text` (already no wider than `width`) to exactly `width` columns.
pub(crate) fn pad(
    text: &str,
    width: usize,
    align: Align,
    measure: &dyn Fn(&str) -> usize,
) -> String {
    let free = width.saturating_sub(measure(text));
    let (left, right) = match align {
        Align::Left => (0, free),
        Align::Center => (free / 2, free - free / 2),
        Align::Right => (free, 0),
    };
    let mut out = String::with_capacity(text.len() + free);
    out.extend(std::iter::repeat_n(' ', left));
    out.push_str(text);
    out.extend(std::iter::repeat_n(' ', right));
    out
}

/// Lays out `left … right` across `width` columns, wrapping either side when needed.
/// Embedded newlines in `left` keep the value on the first line, flush right.
pub(crate) fn key_value(
    left: &str,
    right: &str,
    width: usize,
    measure: &dyn Fn(&str) -> usize,
) -> Vec<String> {
    let width = width.max(1);
    let (lw, rw) = (measure(left), measure(right));
    let single_line = !left.contains('\n') && !right.contains('\n');
    if single_line && (lw + 1 + rw <= width || (lw == 0 && rw <= width)) {
        let gap = width.saturating_sub(lw + rw);
        return vec![format!("{left}{}{right}", " ".repeat(gap))];
    }
    let left_room = width.saturating_sub(rw + 1);
    if !right.contains('\n') && rw > 0 && left_room >= width / 3 && left_room > 0 {
        // Value stays on the first line; the label wraps underneath.
        let mut lines = wrap(left, left_room, measure);
        let first = std::mem::take(&mut lines[0]);
        let mut out = vec![format!(
            "{}{}",
            pad(&first, left_room + 1, Align::Left, measure),
            pad(right, rw, Align::Right, measure)
        )];
        out.extend(
            lines
                .into_iter()
                .skip(1)
                .map(|l| pad(&l, width, Align::Left, measure)),
        );
        return out;
    }
    // Label on its own lines, value right-aligned below.
    let mut out: Vec<String> = wrap(left, width, measure)
        .into_iter()
        .map(|l| pad(&l, width, Align::Left, measure))
        .collect();
    out.extend(
        wrap(right, width, measure)
            .into_iter()
            .map(|l| pad(&l, width, Align::Right, measure)),
    );
    out
}

/// Lays out one table row; every returned line is exactly as wide as the columns plus
/// gaps (the full `width` when at least one column is proportional).
pub(crate) fn columns(
    cols: &[Column],
    width: usize,
    measure: &dyn Fn(&str) -> usize,
) -> Result<Vec<String>> {
    let widths = distribute(cols, width)?;
    let cells: Vec<Vec<String>> = cols
        .iter()
        .zip(&widths)
        .map(|(c, &w)| wrap(&c.text, w, measure))
        .collect();
    for (i, (cell, &w)) in cells.iter().zip(&widths).enumerate() {
        if cell.iter().any(|l| measure(l) > w) {
            return Err(Error::InvalidLayout(format!(
                "column {i} is {w} wide, too narrow for a double-width character"
            )));
        }
    }
    let rows = cells.iter().map(Vec::len).max().unwrap_or(0);
    Ok((0..rows)
        .map(|r| {
            let mut line = String::new();
            for (i, (col, cell)) in cols.iter().zip(&cells).enumerate() {
                if i > 0 {
                    line.push(' ');
                }
                let text = cell.get(r).map_or("", String::as_str);
                line.push_str(&pad(text, widths[i], col.align, measure));
            }
            line
        })
        .collect())
}

/// Column widths for a row on a `width`-column line, validated with checked arithmetic.
fn distribute(cols: &[Column], width: usize) -> Result<Vec<usize>> {
    let overflow = || Error::InvalidLayout("column widths or weights overflow".into());
    if cols.is_empty() {
        return Err(Error::InvalidLayout(
            "a row needs at least one column".into(),
        ));
    }
    let gaps = cols.len() - 1;
    let mut fixed = 0usize;
    let mut flexible = 0usize;
    let mut weights = 0usize;
    for (i, c) in cols.iter().enumerate() {
        match c.width {
            Some(0) => {
                return Err(Error::InvalidLayout(format!(
                    "column {i} has width 0; widths must be at least 1"
                )));
            }
            Some(w) => fixed = fixed.checked_add(w).ok_or_else(overflow)?,
            None if c.weight == 0 => {
                return Err(Error::InvalidLayout(format!(
                    "column {i} has weight 0; weights must be at least 1"
                )));
            }
            None => {
                flexible += 1;
                weights = weights.checked_add(c.weight).ok_or_else(overflow)?;
            }
        }
    }
    // Every proportional column is guaranteed one printer column before sharing the rest.
    let reserved = fixed
        .checked_add(gaps)
        .and_then(|r| r.checked_add(flexible))
        .ok_or_else(overflow)?;
    if reserved > width {
        return Err(Error::InvalidLayout(format!(
            "{fixed} fixed columns + {gaps} gaps + {flexible} flexible columns need {reserved} \
             printer columns, the line has {width}"
        )));
    }
    let mut free = width - reserved;
    let mut remaining_weight = weights;
    let mut widths = Vec::with_capacity(cols.len());
    for c in cols {
        if let Some(w) = c.width {
            widths.push(w);
        } else {
            let share = (free as u128 * c.weight as u128)
                .checked_div(remaining_weight as u128)
                .unwrap_or(0);
            // share <= free, so the conversion and subtraction cannot fail.
            let share = usize::try_from(share).unwrap_or(free).min(free);
            remaining_weight -= c.weight;
            free -= share;
            widths.push(1 + share);
        }
    }
    Ok(widths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> usize {
        s.chars().filter(|&c| !is_zero_width(c)).count()
    }

    #[test]
    fn wraps_words() {
        assert_eq!(wrap("aaa bbb ccc", 7, &m), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4, &m), vec!["abcd", "efgh", "ij"]);
        assert_eq!(wrap("  keep  ", 10, &m), vec!["  keep  "]);
    }

    #[test]
    fn hard_wrap_keeps_combining_marks_with_their_base() {
        assert_eq!(wrap("Ae\u{301}B", 2, &m), vec!["Ae\u{301}", "B"]);
        assert_eq!(clusters("a\u{200D}bc"), vec!["a\u{200D}b", "c"]);
    }

    #[test]
    fn oversized_zwj_sequences_never_overflow_the_line() {
        let joined = "abcdefgh"
            .chars()
            .map(String::from)
            .collect::<Vec<_>>()
            .join("\u{200D}");
        for text in [
            format!("{joined}42"),
            format!("{joined}\u{200D}42"),
            format!("x {joined}\u{200D}i\u{200D}j"),
        ] {
            let lines = wrap(&text, 8, &m);
            assert!(lines.iter().all(|l| m(l) <= 8), "{lines:?}");
            assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
        }
        let row = [Column::left(format!("{joined}\u{200D}42"))];
        let lines = columns(&row, 8, &m).unwrap();
        assert!(lines.iter().all(|l| m(l) == 8), "{lines:?}");
    }

    #[test]
    fn continuation_wraps_against_remaining_room() {
        assert_eq!(wrap_from("bb cc", 6, 3, &m), vec!["bb", "cc"]);
        assert_eq!(wrap_from(" bb cc", 6, 3, &m), vec![" bb", "cc"]);
        assert_eq!(wrap_from("longword", 6, 3, &m), vec!["", "longwo", "rd"]);
    }

    #[test]
    fn key_value_layouts() {
        assert_eq!(
            key_value("Espresso", "990 Ft", 20, &m),
            vec!["Espresso      990 Ft"]
        );
        let lines = key_value("Kürtőskalács fahéjas extra", "1 850 Ft", 24, &m);
        assert_eq!(
            lines,
            vec![
                "Kürtőskalács    1 850 Ft".to_string(),
                format!("fahéjas extra{}", " ".repeat(11)),
            ]
        );
        // Value too wide to share a line: label first, value right-aligned below.
        let lines = key_value("Total", "1 234 567 890 Ft", 16, &m);
        assert_eq!(lines, vec!["Total           ", "1 234 567 890 Ft"]);
    }

    #[test]
    fn key_value_with_embedded_newline_aligns_value_right() {
        let lines = key_value("A\nB", "9", 10, &m);
        assert_eq!(lines, vec!["A        9", "B         "]);
    }

    #[test]
    fn columns_are_exact_width() {
        let row = [
            Column::left("Lángos sajtos tejfölös"),
            Column::right("2x").width(3),
            Column::right("3 980 Ft").width(9),
        ];
        let lines = columns(&row, 32, &m).unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| m(l) == 32));
        assert_eq!(lines[0], "Lángos sajtos       2x  3 980 Ft");
        assert_eq!(lines[1], format!("tejfölös{}", " ".repeat(24)));
    }

    #[test]
    fn extreme_weights_never_exceed_the_line() {
        let row = [Column::left("a").weight(1), Column::left("b").weight(100)];
        let lines = columns(&row, 32, &m).unwrap();
        assert_eq!(m(&lines[0]), 32);
        let row = [Column::left("a").weight(usize::MAX)];
        assert_eq!(m(&columns(&row, 32, &m).unwrap()[0]), 32);
        let row = [
            Column::left("a").weight(usize::MAX),
            Column::left("b").weight(usize::MAX),
        ];
        assert!(matches!(
            columns(&row, 32, &m),
            Err(Error::InvalidLayout(_))
        ));
    }

    #[test]
    fn impossible_layouts_are_errors() {
        for row in [
            vec![],
            vec![Column::left("a").width(0)],
            vec![Column::left("a").weight(0)],
            vec![Column::left("a").width(usize::MAX)],
            vec![
                Column::left("a").width(usize::MAX),
                Column::left("b").width(2),
            ],
            vec![Column::left("a").width(12), Column::left("b").width(6)],
        ] {
            assert!(
                matches!(columns(&row, 16, &m), Err(Error::InvalidLayout(_))),
                "{row:?}"
            );
        }
    }
}

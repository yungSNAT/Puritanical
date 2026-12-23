#![forbid(unsafe_code)]

//! What an elided middle keeps: diff headers, the first line of each file in
//! grep output, and error-like lines with their location line.

use super::{MAX_SALVAGE_LINE, MAX_SALVAGED, is_ascii_digit, push_capped, salvage_line};
use crate::filters::{is_ascii_alpha, parse_grep_match};
use crate::utf16::{
    eq_ascii, find_ascii, is_js_whitespace, push_ascii, push_commas, safe_suffix, starts_with_ascii,
};
use std::collections::BTreeMap;

/// Most a diff or grep shape keeps: what `MAX_SALVAGED` salvaged lines can
/// fill. Past it the middle keeps error-like lines alone, as before.
const KEPT_BUDGET: usize = MAX_SALVAGED * (MAX_SALVAGE_LINE + 1);

/// What the elided middle keeps below the marker, in its order.
#[derive(Default)]
pub(super) struct Kept {
    pub(super) lines: Vec<Vec<u16>>,
    pub(super) diff_headers: usize,
    pub(super) salvaged: usize,
    pub(super) grep_unit: Option<&'static str>,
}

impl Kept {
    fn size(&self) -> usize {
        self.lines.iter().map(|l| l.len() + 1).sum()
    }

    /// At most one heading per salvaged row and one before the tail. Keep
    /// their combined cost within the same allowance as a structured cut.
    fn show_path(&mut self, pending: &mut Option<&[u16]>) {
        const LIMIT: usize = KEPT_BUDGET / (MAX_SALVAGED + 1) - 1;
        let Some(path) = pending.take() else { return };
        self.lines.push(if path.len() <= LIMIT {
            path.to_vec()
        } else {
            let mut short = vec![0x2026];
            short.extend_from_slice(safe_suffix(path, LIMIT - 1));
            short
        });
    }
}

/// A unified diff's file or hunk header, or the path line the git diff
/// filter leaves: any line but a hunk body line, `---` and `+++` as a pair.
fn is_diff_header(lines: &[&[u16]], i: usize) -> bool {
    let l = lines[i];
    if starts_with_ascii(l, b"--- ") {
        return lines
            .get(i + 1)
            .is_some_and(|n| starts_with_ascii(n, b"+++ "));
    }
    if starts_with_ascii(l, b"+++ ") {
        return i > 0 && starts_with_ascii(lines[i - 1], b"--- ");
    }
    !l.is_empty() && !matches!(l[0], 0x0020 | 0x002B | 0x002D | 0x005C)
}

/// A compiler's location line for the error above it, such as rustc's
/// `  --> src/main.rs:4:5`.
fn is_location_line(l: &[u16]) -> bool {
    find_ascii(l, b"--> ").is_some_and(|i| {
        l[i + 4..]
            .windows(2)
            .any(|w| w[0] == u16::from(b':') && is_ascii_digit(w[1]))
    })
}

/// Starts with a number and `:` or `-`, as a grouped grep row does.
fn is_numbered(l: &[u16]) -> bool {
    let digits = l.iter().take_while(|&&u| is_ascii_digit(u)).count();
    digits > 0 && matches!(l.get(digits), Some(0x003A | 0x002D))
}

/// A grouped grep row (`12:text`, or `12-text` for context, not a date or
/// a time of day).
fn is_grep_row(l: &[u16]) -> bool {
    let digit = |i: usize| l.get(i).is_some_and(|&u| is_ascii_digit(u));
    let digits = l.iter().take_while(|&&u| is_ascii_digit(u)).count();
    // Clock and duration prefixes: `09:10:29`, `09:10 `, `01:42.319 `.
    let space = |i: usize| l.get(i).is_some_and(|&u| is_js_whitespace(u));
    let time = digits <= 2
        && digit(digits + 1)
        && digit(digits + 2)
        && (space(digits + 3)
            || (l.get(digits + 3) == Some(&0x003A) && digit(digits + 4))
            || (l.get(digits + 3) == Some(&0x002E)
                && (digits + 4..=digits + 6).all(digit)
                && space(digits + 7)));
    digits > 0
        && match l.get(digits) {
            Some(0x003A) => !time,
            Some(0x002D) => !digit(digits + 1),
            _ => false,
        }
}

/// Grouped names can lack an extension and contain colons. Require a path
/// separator or extension for error-like text, and reject diagnostic prefixes.
fn is_spaced_path(l: &[u16]) -> bool {
    if l.first().is_some_and(|&u| is_js_whitespace(u))
        || l.last().is_some_and(|&u| is_js_whitespace(u))
    {
        return false;
    }
    if salvage_line(l).is_none() {
        return true;
    }
    let path = match l {
        [drive, 0x003A, 0x002F | 0x005C, ..] if is_ascii_alpha(*drive) => &l[2..],
        _ => l,
    };
    if let Some(sep) = path.iter().position(|&u| matches!(u, 0x002F | 0x005C)) {
        return !path[..sep].contains(&0x003A);
    }
    !path.contains(&0x003A)
        && path
            .iter()
            .rposition(|&u| u == 0x002E)
            .is_some_and(|d| is_name(&path[d + 1..]))
}

/// A path the grep shapes missed: a line above a numbered one, such as a
/// path with a space or one whose first row starts with a time. A line with
/// a space and no path shape, such as an error, is not one.
fn is_path_above_row(lines: &[&[u16]], i: usize) -> bool {
    let l = lines[i];
    !l.is_empty()
        && !is_numbered(l)
        && lines.get(i + 1).is_some_and(|n| is_numbered(n))
        && (is_name(l) || is_spaced_path(l))
}

/// Named like a file above a grouped row: a path, or a row such as `5-x`
/// above `10:y`.
fn is_header_shaped(lines: &[&[u16]], i: usize) -> bool {
    is_name(lines[i]) && lines.get(i + 1).is_some_and(|n| is_grep_row(n))
}

/// The number a line starts with.
fn row_number(l: &[u16]) -> u64 {
    l.iter()
        .take_while(|&&u| is_ascii_digit(u))
        .fold(0, |n, &u| {
            n.saturating_mul(10).saturating_add(u64::from(u - 0x30))
        })
}

/// Whether header-shaped `lines[i]`, a row too (such as `123-file`), is a
/// path: after the blank line `rg --heading` prints between files, or first
/// with a number no lower than the next row's, as rows of one file rise.
fn is_numbered_path(lines: &[&[u16]], i: usize) -> bool {
    match i.checked_sub(1) {
        Some(above) => lines[above].is_empty(),
        None => row_number(lines[0]) >= row_number(lines[1]),
    }
}

/// A file name: no whitespace.
fn is_name(p: &[u16]) -> bool {
    !p.is_empty() && !p.iter().any(|&u| is_js_whitespace(u))
}

/// A file path as grep prints it before `:line:`: a name with a `/` or `.`,
/// so a timestamp's `09:10:29` is not read as `file:line:`.
fn is_path(p: &[u16]) -> bool {
    is_name(p) && p.iter().any(|&u| u == 0x002F || u == 0x002E)
}

enum GrepLine<'a> {
    /// `path:12:text`, with its path.
    Match(&'a [u16]),
    /// The path above grouped rows.
    Header,
    Row,
    Separator,
}

fn grep_line<'a>(lines: &[&'a [u16]], i: usize) -> Option<GrepLine<'a>> {
    let l = lines[i];
    if eq_ascii(l, b"--") {
        return Some(GrepLine::Separator);
    }
    let header = is_header_shaped(lines, i);
    if is_grep_row(l) && !(header && is_numbered_path(lines, i)) {
        return Some(GrepLine::Row);
    }
    if let Some((file, _, _)) = parse_grep_match(l).filter(|m| is_path(m.0)) {
        return Some(GrepLine::Match(file));
    }
    (header || is_path_above_row(lines, i)).then_some(GrepLine::Header)
}

struct Grep<'a> {
    shapes: Vec<Option<GrepLine<'a>>>,
    tail_row: bool,
}

/// The grep shape of each line of `lines[start..end]`, when 9 in 10 have
/// one and they name 2 or more files.
fn grep_shapes<'a>(lines: &[&'a [u16]], start: usize, end: usize) -> Option<Grep<'a>> {
    let shapes: Vec<_> = (start..end).map(|i| grep_line(lines, i)).collect();
    // A first line that may be a path or a row is left to the plain cut.
    if start == 0
        && matches!(shapes.first(), Some(Some(GrepLine::Row)))
        && is_header_shaped(lines, 0)
    {
        return None;
    }
    let shaped = shapes.iter().flatten().count();
    let nonempty = lines[start..end].iter().filter(|l| !l.is_empty()).count();
    let mut files = shapes.iter().filter_map(|s| match s {
        Some(GrepLine::Match(f)) => Some(*f),
        Some(GrepLine::Header) => Some(&[][..]),
        _ => None,
    });
    let first_file = files.next()?;
    let one_file = files.all(|f| f == first_file && !f.is_empty());
    (shaped * 10 >= nonempty * 9 && !one_file).then(|| Grep {
        shapes,
        tail_row: lines[end..]
            .iter()
            .find(|l| !eq_ascii(l, b"--"))
            .is_some_and(|l| is_numbered(l)),
    })
}

/// Lines kept from grep output, each with the file whose count goes under it.
struct GrepPick<'a> {
    picked: Vec<(Vec<u16>, Option<&'a [u16]>)>,
    counts: BTreeMap<&'a [u16], usize>,
    /// The rows' path (empty before the first one).
    file: &'a [u16],
    /// Whether that path's first row is still to keep.
    first: bool,
    /// The last path kept.
    shown: &'a [u16],
    salvaged: usize,
}

impl<'a> GrepPick<'a> {
    /// A path kept once is not repeated until a row of it is kept again.
    fn header(&mut self, line: &'a [u16]) {
        self.file = line;
        self.first = !self.counts.contains_key(line);
        if self.first {
            self.counts.insert(line, 0);
            self.picked.push((line.to_vec(), None));
            self.shown = line;
        }
    }

    /// Keeps the rows' path again unless it is the last kept.
    fn show_file(&mut self) {
        if self.shown != self.file && !self.file.is_empty() {
            self.picked.push((self.file.to_vec(), None));
            self.shown = self.file;
        }
    }

    /// Keeps `line` when error-like and fewer than `MAX_SALVAGED` are kept.
    fn salvage(&mut self, line: &[u16], row: bool) -> bool {
        if self.salvaged >= MAX_SALVAGED {
            return false;
        }
        let Some(cand) = salvage_line(line) else {
            return false;
        };
        if row {
            self.show_file();
        }
        self.salvaged += 1;
        self.picked.push((cand, None));
        true
    }

    fn line(&mut self, line: &'a [u16], key: &'a [u16], new: bool, row: bool) {
        if new {
            self.counts.insert(key, 0);
            self.picked.push((line.to_vec(), Some(key)));
        } else if !self.salvage(line, row) {
            *self.counts.entry(key).or_insert(0) += 1;
        }
    }

    /// The picks in order, each first line with the count of its file's others.
    fn into_kept(self) -> Kept {
        // Extensionless headings above numbered rows can also be log sections.
        let files = self
            .counts
            .keys()
            .any(|path| is_path(path) || path.contains(&0x005C));
        let mut kept = Kept {
            grep_unit: Some(if files { "file" } else { "group" }),
            salvaged: self.salvaged,
            ..Kept::default()
        };
        for (line, key) in self.picked {
            kept.lines.push(line);
            if let Some(&n) = key.and_then(|k| self.counts.get(k)).filter(|&&n| n > 0) {
                let mut more = Vec::with_capacity(16);
                push_ascii(&mut more, "... +");
                push_commas(&mut more, n);
                push_ascii(&mut more, " more");
                kept.lines.push(more);
            }
        }
        kept
    }
}

/// Grep output: the first line of each file, wherever its lines are, with a
/// count of its other lines, and error-like lines (at most `MAX_SALVAGED`)
/// under their path. The middle is `lines[start..end]`.
fn keep_grep(middle: &[&[u16]], grep: &Grep<'_>) -> Option<Kept> {
    let mut p = GrepPick {
        picked: Vec::new(),
        counts: BTreeMap::new(),
        file: &[],
        first: true,
        shown: &[],
        salvaged: 0,
    };
    let mut used = 0;
    for (&line, shape) in middle.iter().zip(&grep.shapes) {
        let start = p.picked.len();
        match shape {
            Some(GrepLine::Header) => p.header(line),
            Some(GrepLine::Match(f)) => p.line(line, f, !p.counts.contains_key(f), false),
            Some(GrepLine::Row) => {
                let new = std::mem::take(&mut p.first);
                p.line(line, p.file, new, true);
            }
            Some(GrepLine::Separator) => {}
            None => {
                p.salvage(line, is_numbered(line));
            }
        }
        // Once the picks alone exceed the budget, stop copying lines and
        // indexing files. The remaining counts could only add to their size.
        for (row, _) in &p.picked[start..] {
            used += row.len() + 1;
            if used > KEPT_BUDGET {
                return None;
            }
        }
    }
    // Rows that run on into the tail sit under their own path.
    if grep.tail_row {
        p.show_file();
    }
    Some(p.into_kept())
}

/// Error-like lines (at most `MAX_SALVAGED`, each with the location line
/// under it) and each line `header` picks.
fn keep_salvage(
    middle: &[&[u16]],
    header: impl Fn(usize) -> bool,
    grep: Option<&Grep<'_>>,
) -> Kept {
    let mut kept = Kept::default();
    let mut pending = None;
    let mut i = 0;
    while i < middle.len() {
        let line = middle[i];
        let shape = grep.and_then(|g| g.shapes[i].as_ref());
        i += 1;
        if matches!(shape, Some(GrepLine::Header)) {
            pending = Some(line);
            // A path named like an error is not one.
            if is_spaced_path(line) {
                continue;
            }
        }
        if header(i - 1) {
            kept.lines.push(line.to_vec());
            kept.diff_headers += 1;
        } else if kept.salvaged < MAX_SALVAGED
            && let Some(mut cand) = salvage_line(line)
        {
            match shape {
                Some(GrepLine::Header) => pending = None,
                // A row can start like a time of day: `88:12 failed`.
                None | Some(GrepLine::Row) if is_numbered(line) => kept.show_path(&mut pending),
                _ => {}
            }
            if let Some(&next) = middle.get(i).filter(|n| is_location_line(n)) {
                cand.push(0x000A);
                match salvage_line(next) {
                    Some(window) => cand.extend(window),
                    None => push_capped(&mut cand, next),
                }
                i += 1;
            }
            kept.lines.push(cand);
            kept.salvaged += 1;
        }
    }
    if grep.is_some_and(|g| g.tail_row) {
        kept.show_path(&mut pending);
    }
    kept
}

/// What the middle keeps: diff headers when it holds a hunk and at most
/// half its lines are headers, the first line of each file for grep
/// output, else error-like lines. Either shape keeps at most `KEPT_BUDGET`.
/// The middle is `lines[start..end]`. A plain fallback keeps the paths of
/// surviving grouped rows, even when the per-file summary would be too long.
pub(super) fn keep_middle(lines: &[&[u16]], start: usize, end: usize, structured: bool) -> Kept {
    let middle = &lines[start..end];
    let header = |i: usize| is_diff_header(lines, start + i);
    let diff = middle.iter().any(|l| starts_with_ascii(l, b"@@ -"))
        && (0..middle.len()).filter(|&i| header(i)).count() <= middle.len() / 2;
    let grep = if diff {
        None
    } else {
        grep_shapes(lines, start, end)
    };
    if structured {
        let kept = match &grep {
            Some(g) => keep_grep(middle, g),
            None if diff => Some(keep_salvage(middle, header, None)),
            None => return keep_salvage(middle, |_| false, None),
        };
        if let Some(kept) = kept.filter(|k| k.size() <= KEPT_BUDGET) {
            return kept;
        }
    }
    // A compact cut still needs the file each error and trailing row belongs to.
    keep_salvage(middle, |_| false, grep.as_ref())
}

#[cfg(test)]
mod tests {
    use super::{KEPT_BUDGET, Kept, grep_shapes, keep_grep, keep_middle};
    use crate::utf16::{split_lf, u16_from_str};

    #[test]
    fn fallback_headings_share_the_budget_including_their_newlines() {
        // Twelve errors and the first row of the tail can each need a heading.
        let suffix = "x".repeat(275);
        let path = u16_from_str(&format!("ab{suffix}"));
        let mut kept = Kept::default();
        kept.show_path(&mut Some(&path[1..]));
        kept.show_path(&mut Some(&path));
        assert_eq!(kept.lines[0], path[1..]);
        assert_eq!(kept.lines[1], u16_from_str(&format!("…{suffix}")));
    }

    #[test]
    fn stop_picking_files_as_soon_as_their_rows_exceed_the_budget() {
        let mut text = String::from("a.rs:1:hit\nb.rs:2:");
        text.push_str(&"x".repeat(KEPT_BUDGET - text.len() - 1));
        for fits in [true, false] {
            let input = u16_from_str(&text);
            let lines = split_lf(&input);
            let grep = grep_shapes(&lines, 0, lines.len()).unwrap();
            assert_eq!(keep_grep(&lines, &grep).is_some(), fits);
            text.push('x');
        }
    }

    #[test]
    fn a_search_summary_needs_nine_matching_rows_in_ten() {
        let rows = "a.rs:1:hit\n".repeat(8);
        let input = u16_from_str(&format!("{rows}b.rs:1:hit\nnoise\nnoise"));
        let lines = split_lf(&input);
        assert!(grep_shapes(&lines, 0, 10).is_some());
        assert!(grep_shapes(&lines, 1, 11).is_none());
    }

    #[test]
    fn diff_headers_may_fill_at_most_half_the_middle() {
        let input = u16_from_str("@@ -1 +1 @@\nfile.rs\n-old\n+new");
        let lines = split_lf(&input);
        assert_eq!(keep_middle(&lines, 0, 4, true).diff_headers, 2);
        assert_eq!(keep_middle(&lines, 0, 3, true).diff_headers, 0);
    }
}

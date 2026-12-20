#![forbid(unsafe_code)]

//! What an elided middle keeps: diff headers, the first line of each file in
//! grep output, and error-like lines with their location line.

use super::{MAX_SALVAGE_LINE, MAX_SALVAGED, is_ascii_digit, push_capped, salvage_line};
use crate::filters::parse_grep_match;
use crate::utf16::{
    eq_ascii, find_ascii, is_js_whitespace, push_ascii, push_commas, starts_with_ascii,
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
    pub(super) grep: bool,
}

impl Kept {
    fn size(&self) -> usize {
        self.lines.iter().map(|l| l.len() + 1).sum()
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
    // `09:10:29`
    let time = digits <= 2
        && digit(digits + 1)
        && digit(digits + 2)
        && l.get(digits + 3) == Some(&0x003A)
        && digit(digits + 4);
    digits > 0
        && match l.get(digits) {
            Some(0x003A) => !time,
            Some(0x002D) => !digit(digits + 1),
            _ => false,
        }
}

/// A path with a space, as `grep` or `rg` prints it above its rows: no edge
/// whitespace and no `:` (an error line has one), and a `/` or `\` or a file
/// extension.
fn is_spaced_path(l: &[u16]) -> bool {
    let (Some(&first), Some(&last)) = (l.first(), l.last()) else {
        return false;
    };
    let ext = l.iter().rposition(|&u| u == 0x002E).is_some_and(|d| {
        (2..=9).contains(&(l.len() - d)) && l[d + 1..].iter().all(|&u| is_name_unit(u))
    });
    !is_js_whitespace(first)
        && !is_js_whitespace(last)
        && !l.contains(&0x003A)
        && (ext || l.iter().any(|&u| u == 0x002F || u == 0x005C))
}

/// A letter or digit, as a file extension holds.
fn is_name_unit(u: u16) -> bool {
    u < 0x80 && (u as u8).is_ascii_alphanumeric()
}

/// A path the grep shapes missed: a line above a numbered one, such as a
/// path with a space or one whose first row starts with a time. A line with
/// a space and no path shape, such as an error, is not one.
fn is_path_above_row(lines: &[&[u16]], i: usize) -> bool {
    let l = lines[i];
    !l.is_empty()
        && !is_numbered(l)
        && (is_name(l) || is_spaced_path(l))
        && lines.get(i + 1).is_some_and(|n| is_numbered(n))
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

/// The grep shape of each line of `lines[start..end]`, when 9 in 10 have
/// one and they name 2 or more files.
fn grep_shapes<'a>(
    lines: &[&'a [u16]],
    start: usize,
    end: usize,
) -> Option<Vec<Option<GrepLine<'a>>>> {
    let shapes: Vec<_> = (start..end).map(|i| grep_line(lines, i)).collect();
    // A first line that may be a path or a row is left to the plain cut.
    if start == 0
        && matches!(shapes.first(), Some(Some(GrepLine::Row)))
        && is_header_shaped(lines, 0)
    {
        return None;
    }
    let shaped = shapes.iter().flatten().count();
    let lines = lines[start..end].iter().filter(|l| !l.is_empty()).count();
    let mut files = shapes.iter().filter_map(|s| match s {
        Some(GrepLine::Match(f)) => Some(*f),
        Some(GrepLine::Header) => Some(&[][..]),
        _ => None,
    });
    let first_file = files.next()?;
    let one_file = files.all(|f| f == first_file && !f.is_empty());
    (shaped * 10 >= lines * 9 && !one_file).then_some(shapes)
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
}

/// Grep output: the first line of each file, wherever its lines are, with a
/// count of its other lines, and error-like lines (at most `MAX_SALVAGED`)
/// under their path. The middle is `lines[start..end]`.
fn keep_grep(lines: &[&[u16]], start: usize, end: usize) -> Option<Kept> {
    let shapes = grep_shapes(lines, start, end)?;
    let mut p = GrepPick {
        picked: Vec::new(),
        counts: BTreeMap::new(),
        file: &[],
        first: true,
        shown: &[],
        salvaged: 0,
    };
    for (i, (&line, shape)) in lines[start..end].iter().zip(shapes).enumerate() {
        match shape {
            Some(GrepLine::Header) => p.header(line),
            None if is_path_above_row(lines, start + i) => p.header(line),
            Some(GrepLine::Match(f)) => p.line(line, f, !p.counts.contains_key(f), false),
            Some(GrepLine::Row) => {
                let new = std::mem::take(&mut p.first);
                p.line(line, p.file, new, true);
            }
            Some(GrepLine::Separator) => {}
            None => {
                p.salvage(line, false);
            }
        }
    }
    // Rows that run on into the tail sit under their own path.
    let tail = lines[end..].iter().find(|l| !eq_ascii(l, b"--"));
    if tail.is_some_and(|l| is_grep_row(l)) {
        p.show_file();
    }
    let mut kept = Kept {
        grep: true,
        salvaged: p.salvaged,
        ..Kept::default()
    };
    for (line, key) in p.picked {
        kept.lines.push(line);
        if let Some(&n) = key.and_then(|k| p.counts.get(k)).filter(|&&n| n > 0) {
            let mut more = Vec::with_capacity(16);
            push_ascii(&mut more, "... +");
            push_commas(&mut more, n);
            push_ascii(&mut more, " more");
            kept.lines.push(more);
        }
    }
    Some(kept)
}

/// Error-like lines (at most `MAX_SALVAGED`, each with the location line
/// under it) and each line `header` picks.
fn keep_salvage(middle: &[&[u16]], header: impl Fn(usize) -> bool) -> Kept {
    let mut kept = Kept::default();
    let mut i = 0;
    while i < middle.len() {
        let line = middle[i];
        i += 1;
        if header(i - 1) {
            kept.lines.push(line.to_vec());
            kept.diff_headers += 1;
        } else if kept.salvaged < MAX_SALVAGED
            && let Some(mut cand) = salvage_line(line)
        {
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
    kept
}

/// What the middle keeps: diff headers when it holds a hunk and at most
/// half its lines are headers, the first line of each file for grep
/// output, else error-like lines. Either shape keeps at most `KEPT_BUDGET`.
/// The middle is `lines[start..end]`; `structured` false skips the shapes.
pub(super) fn keep_middle(lines: &[&[u16]], start: usize, end: usize, structured: bool) -> Kept {
    let middle = &lines[start..end];
    let header = |i: usize| is_diff_header(lines, start + i);
    let plain = || keep_salvage(middle, |_| false);
    if !structured {
        return plain();
    }
    let kept = if middle.iter().any(|l| starts_with_ascii(l, b"@@ -"))
        && (0..middle.len()).filter(|&i| header(i)).count() <= middle.len() / 2
    {
        keep_salvage(middle, header)
    } else {
        keep_grep(lines, start, end).unwrap_or_else(plain)
    };
    if kept.size() <= KEPT_BUDGET {
        kept
    } else {
        plain()
    }
}

#![forbid(unsafe_code)]

//! Git diff header compaction and diffstat collapsing.

use super::{is_ascii_digit, is_ascii_hex_lower};
use crate::utf16::{eq_ascii, find_ascii, is_js_whitespace, push_ascii, starts_with_ascii};

fn step_diff_mode_or_rename(h: &[u16], path: &mut Vec<u16>, notes: &mut Vec<Vec<u16>>) -> bool {
    if starts_with_ascii_digits_after(h, b"new file mode ") {
        notes.push(b"new".iter().map(|&x| u16::from(x)).collect());
        return true;
    }
    if starts_with_ascii_digits_after(h, b"deleted file mode ") {
        notes.push(b"deleted".iter().map(|&x| u16::from(x)).collect());
        return true;
    }
    if let Some(m) = starts_with_digits_slice(h, b"old mode ") {
        let mut note = Vec::new();
        push_ascii(&mut note, "mode ");
        note.extend_from_slice(m);
        notes.push(note);
        return true;
    }
    if let Some(m) = starts_with_digits_slice(h, b"new mode ") {
        let mut note = Vec::new();
        push_ascii(&mut note, "-> ");
        note.extend_from_slice(m);
        notes.push(note);
        return true;
    }
    if let Some(from) = starts_with_ascii(h, b"rename from ")
        .then(|| &h[12..])
        .or_else(|| starts_with_ascii(h, b"copy from ").then(|| &h[10..]))
    {
        let mut renamed = Vec::with_capacity(from.len() + 4 + path.len());
        renamed.extend_from_slice(from);
        push_ascii(&mut renamed, " -> ");
        renamed.extend_from_slice(path);
        *path = renamed;
        return true;
    }
    false
}

fn step_diff_header_line(h: &[u16], path: &mut Vec<u16>, notes: &mut Vec<Vec<u16>>) -> bool {
    if is_diff_index_line(h)
        || starts_with_ascii(h, b"similarity index ")
        || starts_with_ascii(h, b"dissimilarity index ")
        || starts_with_ascii(h, b"rename to ")
        || starts_with_ascii(h, b"copy to ")
        || starts_with_ascii(h, b"--- a/")
        || eq_ascii(h, b"--- /dev/null")
        || eq_ascii(h, b"+++ /dev/null")
    {
        return true;
    }
    if step_diff_mode_or_rename(h, path, notes) {
        return true;
    }
    if let Some(new_p) = starts_with_ascii(h, b"+++ b/").then(|| &h[6..]) {
        if !new_p.is_empty() && find_ascii(path, b" -> ").is_none() {
            *path = new_p.to_vec();
        }
        return true;
    }
    false
}

pub(crate) fn compact_diff(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let Some((_a, b_path)) = parse_diff_git_header(&lines[i]) else {
            out.push(lines[i].clone());
            i += 1;
            continue;
        };
        let mut path = b_path.to_vec();
        let mut notes: Vec<Vec<u16>> = Vec::new();
        let mut j = i + 1;
        while j < lines.len() && step_diff_header_line(&lines[j], &mut path, &mut notes) {
            j += 1;
        }
        if !notes.is_empty() {
            push_ascii(&mut path, " (");
            for (k, n) in notes.iter().enumerate() {
                if k > 0 {
                    path.push(u16::from(b' '));
                }
                path.extend_from_slice(n);
            }
            path.push(u16::from(b')'));
        }
        out.push(path);
        i = j;
    }
    out
}

fn parse_diff_git_header(l: &[u16]) -> Option<(&[u16], &[u16])> {
    let rest = starts_with_ascii(l, b"diff --git a/").then(|| &l[13..])?;
    (0..=rest.len().saturating_sub(3))
        .rev()
        .find(|&k| starts_with_ascii(&rest[k..], b" b/"))
        .map(|k| (&rest[..k], &rest[k + 3..]))
}

fn is_diff_index_line(h: &[u16]) -> bool {
    let Some(rest) = starts_with_ascii(h, b"index ").then(|| &h[6..]) else {
        return false;
    };
    let left = rest.iter().take_while(|&&u| is_ascii_hex_lower(u)).count();
    left > 0
        && starts_with_ascii(&rest[left..], b"..")
        && rest.get(left + 2).is_some_and(|&u| is_ascii_hex_lower(u))
}

fn starts_with_ascii_digits_after(h: &[u16], prefix: &[u8]) -> bool {
    starts_with_ascii(h, prefix) && h.get(prefix.len()).is_some_and(|&u| is_ascii_digit(u))
}

fn starts_with_digits_slice<'a>(h: &'a [u16], prefix: &[u8]) -> Option<&'a [u16]> {
    if !starts_with_ascii(h, prefix) {
        return None;
    }
    let rest = &h[prefix.len()..];
    let n = rest.iter().take_while(|&&u| is_ascii_digit(u)).count();
    (n > 0).then(|| &rest[..n])
}

fn parse_stat_rhs(rhs: &[u16]) -> Option<&[u16]> {
    if starts_with_ascii(rhs, b"Bin ") {
        return Some(rhs);
    }
    let digits = rhs.iter().take_while(|&&u| is_ascii_digit(u)).count();
    if digits == 0 {
        return None;
    }
    let after = &rhs[digits..];
    let tail = after.strip_prefix(&[u16::from(b' ')]).unwrap_or(after);
    tail.iter()
        .all(|&u| u == u16::from(b'+') || u == u16::from(b'-'))
        .then_some(&rhs[..digits])
}

fn parse_stat_line(line: &[u16]) -> Option<(&[u16], &[u16])> {
    if line.first() != Some(&u16::from(b' ')) || line.get(1).is_none_or(|&u| is_js_whitespace(u)) {
        return None;
    }
    let body = &line[1..];
    for pos in 1..body.len() {
        if !is_js_whitespace(body[pos]) {
            continue;
        }
        let mut ws1_end = pos;
        while ws1_end < body.len() && is_js_whitespace(body[ws1_end]) {
            ws1_end += 1;
        }
        if body.get(ws1_end) != Some(&u16::from(b'|')) {
            continue;
        }
        let mut ws2_end = ws1_end + 1;
        while ws2_end < body.len() && is_js_whitespace(body[ws2_end]) {
            ws2_end += 1;
        }
        if ws2_end > ws1_end + 1
            && let Some(rhs) = parse_stat_rhs(&body[ws2_end..])
        {
            return Some((&body[..pos], rhs));
        }
    }
    None
}

type StatSummary<'a> = (&'a [u16], Option<&'a [u16]>, Option<&'a [u16]>);

fn parse_stat_noun_count<'a>(
    slice: &'a [u16],
    plural: &[u8],
    singular: &[u8],
) -> Option<(&'a [u16], &'a [u16])> {
    let d_len = slice.iter().take_while(|&&u| is_ascii_digit(u)).count();
    if d_len == 0 {
        return None;
    }
    let after_d = &slice[d_len..];
    let rest = starts_with_ascii(after_d, plural)
        .then(|| &after_d[plural.len()..])
        .or_else(|| starts_with_ascii(after_d, singular).then(|| &after_d[singular.len()..]))?;
    Some((&slice[..d_len], rest))
}

fn parse_stat_summary(line: &[u16]) -> Option<StatSummary<'_>> {
    let after_sp = line.strip_prefix(&[u16::from(b' ')])?;
    let (files, mut rest) = parse_stat_noun_count(after_sp, b" files changed", b" file changed")?;
    let mut ins = None;
    let mut del = None;
    if let Some(d_slice) = starts_with_ascii(rest, b", ").then(|| &rest[2..])
        && let Some((ins_n, after_ins)) =
            parse_stat_noun_count(d_slice, b" insertions(+)", b" insertion(+)")
    {
        ins = Some(ins_n);
        rest = after_ins;
    }
    if !rest.is_empty() {
        let d_slice = starts_with_ascii(rest, b", ").then(|| &rest[2..])?;
        let (del_n, after_del) = parse_stat_noun_count(d_slice, b" deletions(-)", b" deletion(-)")?;
        if !after_del.is_empty() {
            return None;
        }
        del = Some(del_n);
    }
    Some((files, ins, del))
}

pub(crate) fn compact_stat(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let mut out = lines.clone();
    for i in 0..lines.len() {
        let Some((files, ins, del)) = parse_stat_summary(&lines[i]) else {
            continue;
        };
        let mut summary = files.to_vec();
        push_ascii(
            &mut summary,
            if eq_ascii(files, b"1") {
                " file"
            } else {
                " files"
            },
        );
        if let Some(ins_n) = ins {
            push_ascii(&mut summary, " +");
            summary.extend_from_slice(ins_n);
        }
        if let Some(del_n) = del {
            push_ascii(&mut summary, " -");
            summary.extend_from_slice(del_n);
        }
        out[i] = summary;

        let mut j = i;
        while j > 0 {
            j -= 1;
            let Some((path, stat)) = parse_stat_line(&lines[j]) else {
                break;
            };
            let mut row = path.to_vec();
            push_ascii(&mut row, " | ");
            row.extend_from_slice(stat);
            out[j] = row;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{compact_diff, compact_stat};
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    fn run(f: fn(Vec<Vec<u16>>) -> Vec<Vec<u16>>, lines: &[&str]) -> Vec<String> {
        f(lines.iter().copied().map(u16_from_str).collect())
            .iter()
            .map(Vec::as_slice)
            .map(str_from_u16_lossy)
            .collect()
    }

    #[test]
    fn diff_headers_collapse_to_one_path_line() {
        let out = run(
            compact_diff,
            &[
                "diff --git a/src/app.rs b/src/app.rs",
                "index 3f2a1bc..9d8e7f0 100644",
                "--- a/src/app.rs",
                "+++ b/src/app.rs",
                "@@ -1,3 +1,3 @@",
                " fn main() {",
                "-    run(1);",
                "+    run(2);",
                " }",
                "diff --git a/docs/new.md b/docs/new.md",
                "new file mode 100644",
                "index 0000000..e69de29",
                "--- /dev/null",
                "+++ b/docs/new.md",
                "@@ -0,0 +1 @@",
                "+# Notes",
            ],
        );
        assert_eq!(
            out,
            [
                "src/app.rs",
                "@@ -1,3 +1,3 @@",
                " fn main() {",
                "-    run(1);",
                "+    run(2);",
                " }",
                "docs/new.md (new)",
                "@@ -0,0 +1 @@",
                "+# Notes",
            ]
        );
    }

    #[test]
    fn diff_headers_name_deleted_files_and_mode_changes() {
        let out = run(
            compact_diff,
            &[
                "diff --git a/old.txt b/old.txt",
                "deleted file mode 100644",
                "index 5716ca5..0000000",
                "--- a/old.txt",
                "+++ /dev/null",
                "@@ -1 +0,0 @@",
                "-bye",
                "diff --git a/run.sh b/run.sh",
                "old mode 100644",
                "new mode 100755",
            ],
        );
        assert_eq!(
            out,
            [
                "old.txt (deleted)",
                "@@ -1 +0,0 @@",
                "-bye",
                "run.sh (mode 100644 -> 100755)",
            ]
        );
    }

    #[test]
    fn diff_headers_collapse_renames_copies_and_binaries() {
        let out = run(
            compact_diff,
            &[
                "diff --git a/lib/util.rs b/lib/helpers.rs",
                "similarity index 92%",
                "rename from lib/util.rs",
                "rename to lib/helpers.rs",
                "index 1111111..2222222 100644",
                "--- a/lib/util.rs",
                "+++ b/lib/helpers.rs",
                "@@ -1 +1 @@",
                "-old",
                "+new",
                "diff --git a/a.txt b/b.txt",
                "similarity index 100%",
                "copy from a.txt",
                "copy to b.txt",
                "diff --git a/big.c b/big.c",
                "dissimilarity index 85%",
                "index aaaaaaa..bbbbbbb 100644",
                "--- a/big.c",
                "+++ b/big.c",
                "@@ -1 +1 @@",
                "-int a;",
                "+long a;",
                "diff --git a/logo.png b/logo.png",
                "index 0a1b2c3..4d5e6f7 100644",
                "Binary files a/logo.png and b/logo.png differ",
            ],
        );
        assert_eq!(
            out,
            [
                "lib/util.rs -> lib/helpers.rs",
                "@@ -1 +1 @@",
                "-old",
                "+new",
                "a.txt -> b.txt",
                "big.c",
                "@@ -1 +1 @@",
                "-int a;",
                "+long a;",
                "logo.png",
                "Binary files a/logo.png and b/logo.png differ",
            ]
        );
    }

    #[test]
    fn diff_lines_that_are_not_headers_pass_through() {
        let cases: &[(&[&str], &[&str])] = &[
            // No " b/" path, so not a header.
            (&["diff --git a/odd"], &["diff --git a/odd"]),
            // A header at the end of the output still becomes a path line.
            (
                &["diff --git a/x.txt b/x.txt", "index 1a2b3c4..5d6e7f8"],
                &["x.txt"],
            ),
            // A mode line without digits ends the header.
            (
                &["diff --git a/y.txt b/y.txt", "old mode unknown"],
                &["y.txt", "old mode unknown"],
            ),
            // So does an index line without a lower-case hash range.
            (
                &["diff --git a/z.txt b/z.txt", "index 1A2B..3C4D"],
                &["z.txt", "index 1A2B..3C4D"],
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(run(compact_diff, input), *expected, "input {input:?}");
        }
    }

    #[test]
    fn diffstat_rows_and_summaries_are_shortened() {
        let cases: &[(&[&str], &[&str])] = &[
            (
                &[
                    " src/app.rs     |  4 ++--",
                    " docs/new.md    |  1 +",
                    " logo.png       | Bin 0 -> 2048 bytes",
                    " 3 files changed, 3 insertions(+), 2 deletions(-)",
                ],
                &[
                    "src/app.rs | 4",
                    "docs/new.md | 1",
                    "logo.png | Bin 0 -> 2048 bytes",
                    "3 files +3 -2",
                ],
            ),
            (
                &[" old.txt | 1 -", " 1 file changed, 1 deletion(-)"],
                &["old.txt | 1", "1 file -1"],
            ),
            (
                &[
                    "    Update notes",
                    "",
                    " notes.md | 2 ++",
                    " 1 file changed, 2 insertions(+)",
                ],
                &["    Update notes", "", "notes.md | 2", "1 file +2"],
            ),
            // A row whose right side is not a count stops the walk back.
            (
                &[" Name | Value", " 1 file changed, 1 insertion(+)"],
                &[" Name | Value", "1 file +1"],
            ),
            // A row with text after the plus and minus signs is not a stat row.
            (
                &[" a.js | 3 ++x", " 1 file changed, 3 insertions(+)"],
                &[" a.js | 3 ++x", "1 file +3"],
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(run(compact_stat, input), *expected, "input {input:?}");
        }
    }

    #[test]
    fn diffstat_lookalike_summaries_are_left_alone() {
        let cases: &[&[&str]] = &[
            &[
                " a.js | 3 ++-",
                " 1 file changed, 2 insertions(+), 1 deletion(-), 1 rename",
            ],
            &[" a.js | 3 ++-", " 1 file changed; 3 insertions(+)"],
            &[" a.js | 3 ++-", " 1 file changed, 3 renames"],
            &[" a.js | 3 ++-", " 3 apples"],
            &["1 file changed, 3 insertions(+)"],
        ];
        for input in cases {
            assert_eq!(run(compact_stat, input), *input, "input {input:?}");
        }
    }
}

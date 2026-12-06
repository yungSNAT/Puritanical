#![forbid(unsafe_code)]

//! Git log compaction: collapsed headers, ISO dates and capped commit bodies.

use super::{is_ascii_alpha, is_ascii_digit, is_ascii_hex_lower};
use crate::utf16::{
    eq_ascii, is_js_whitespace, is_js_word, push_ascii, push_usize, starts_with_ascii, trim,
};

const MONTHS: &[(&[u8], &str)] = &[
    (b"Jan", "01"),
    (b"Feb", "02"),
    (b"Mar", "03"),
    (b"Apr", "04"),
    (b"May", "05"),
    (b"Jun", "06"),
    (b"Jul", "07"),
    (b"Aug", "08"),
    (b"Sep", "09"),
    (b"Oct", "10"),
    (b"Nov", "11"),
    (b"Dec", "12"),
];

fn is_commit_header(l: &[u16]) -> Option<(&[u16], &[u16])> {
    let rest = starts_with_ascii(l, b"commit ").then(|| &l[7..])?;
    (rest.len() >= 40 && rest[..40].iter().all(|&u| is_ascii_hex_lower(u)))
        .then(|| (&rest[..40], &rest[40..]))
}

fn strip_author_email(raw: &[u16]) -> &[u16] {
    if raw.last() != Some(&u16::from(b'>')) {
        return raw;
    }
    if let Some(open) = raw.iter().rposition(|&u| u == u16::from(b'<'))
        && !raw[open + 1..raw.len() - 1].contains(&u16::from(b'>'))
    {
        let mut k = open;
        while k > 0 && is_js_whitespace(raw[k - 1]) {
            k -= 1;
        }
        return &raw[..k];
    }
    raw
}

fn month_num_u16(m: &[u16]) -> Option<&'static str> {
    MONTHS
        .iter()
        .find(|&&(k, _)| eq_ascii(m, k))
        .map(|&(_, v)| v)
}

fn parse_year_after_hms(raw: &[u16], mut k: usize) -> Option<&[u16]> {
    let t_start = k;
    while k < raw.len() && (is_ascii_digit(raw[k]) || raw[k] == u16::from(b':')) {
        k += 1;
    }
    if k == t_start || raw.get(k) != Some(&u16::from(b' ')) {
        return None;
    }
    k += 1;
    let valid = raw.len() == k + 10
        && raw[k..k + 4].iter().all(|&u| is_ascii_digit(u))
        && raw[k + 4] == u16::from(b' ')
        && matches!(raw[k + 5], 0x002B | 0x002D)
        && raw[k + 6..k + 10].iter().all(|&u| is_ascii_digit(u));
    valid.then_some(&raw[k..k + 4])
}

fn short_date(raw: &[u16]) -> Vec<u16> {
    if raw.len() >= 20
        && raw[..3].iter().all(|&u| is_js_word(u))
        && raw[3] == u16::from(b' ')
        && raw[4..7].iter().all(|&u| is_js_word(u))
        && raw[7] == u16::from(b' ')
        && let Some(mon) = month_num_u16(&raw[4..7])
    {
        let mut k = 8;
        while k < raw.len() && is_ascii_digit(raw[k]) && k - 8 < 2 {
            k += 1;
        }
        let day = &raw[8..k];
        if !day.is_empty()
            && raw.get(k) == Some(&u16::from(b' '))
            && let Some(year) = parse_year_after_hms(raw, k + 1)
        {
            let mut out = year.to_vec();
            out.push(u16::from(b'-'));
            push_ascii(&mut out, mon);
            out.push(u16::from(b'-'));
            if day.len() == 1 {
                out.push(u16::from(b'0'));
            }
            out.extend_from_slice(day);
            return out;
        }
    }
    raw.to_vec()
}

fn collect_unique_authors(lines: &[Vec<u16>]) -> Vec<Vec<u16>> {
    let mut authors: Vec<Vec<u16>> = Vec::new();
    for l in lines {
        if starts_with_ascii(l, b"Author:") && l.get(7).is_some_and(|&u| is_js_whitespace(u)) {
            let mut k = 7;
            while k < l.len() && is_js_whitespace(l[k]) {
                k += 1;
            }
            let a = strip_author_email(&l[k..]).to_vec();
            if !authors.iter().any(|x| x == &a) {
                authors.push(a);
            }
        }
    }
    authors
}

fn parse_commit_meta_line(line: &[u16]) -> Option<(u8, &[u16])> {
    let (kind, after_colon) = if starts_with_ascii(line, b"Merge:") {
        (0u8, &line[6..])
    } else if starts_with_ascii(line, b"Author:") {
        (1u8, &line[7..])
    } else if starts_with_ascii(line, b"Date:") {
        (2u8, &line[5..])
    } else {
        return None;
    };
    let k = after_colon
        .iter()
        .take_while(|&&u| is_js_whitespace(u))
        .count();
    (k > 0).then_some((kind, &after_colon[k..]))
}

fn parse_commit_meta(
    lines: &[Vec<u16>],
    start: usize,
    one_author: Option<&[u16]>,
) -> (Vec<u16>, Vec<u16>, usize) {
    let mut meta = Vec::new();
    let mut merge = Vec::new();
    let mut j = start;
    while let Some((kind, val)) = lines.get(j).and_then(|l| parse_commit_meta_line(l)) {
        match kind {
            0 => {
                merge.clear();
                push_ascii(&mut merge, " merge ");
                merge.extend_from_slice(val);
            }
            1 if one_author.is_none() => {
                meta.push(u16::from(b' '));
                meta.extend_from_slice(strip_author_email(val));
            }
            2 => {
                let mut prefix = vec![u16::from(b' ')];
                prefix.extend_from_slice(&short_date(val));
                prefix.extend_from_slice(&meta);
                meta = prefix;
            }
            _ => {}
        }
        j += 1;
    }
    (meta, merge, j)
}

fn collect_commit_body(lines: &[Vec<u16>], meta_end: usize) -> (Vec<&[u16]>, usize) {
    let mut b_idx = meta_end + usize::from(lines.get(meta_end).is_some_and(Vec::is_empty));
    let mut body: Vec<&[u16]> = Vec::new();
    while b_idx < lines.len()
        && (starts_with_ascii(&lines[b_idx], b"    ") || trim(&lines[b_idx]).is_empty())
    {
        if !trim(&lines[b_idx]).is_empty() {
            body.push(&lines[b_idx][4..]);
        } else if b_idx + 1 < lines.len() && !starts_with_ascii(&lines[b_idx + 1], b"    ") {
            b_idx += 1;
            break;
        }
        b_idx += 1;
    }
    (body, b_idx)
}

fn emit_commit_block(
    hash: &[u16],
    rest_hdr: &[u16],
    meta: &[u16],
    merge: &[u16],
    body: &[&[u16]],
    many: bool,
    out: &mut Vec<Vec<u16>>,
) {
    const BODY_CAP: usize = 3;
    let subject = body.first().copied().unwrap_or(&[]);
    let body_rest = if body.is_empty() { &[][..] } else { &body[1..] };

    let mut hdr = hash[..10].to_vec();
    hdr.extend_from_slice(rest_hdr);
    hdr.extend_from_slice(merge);
    hdr.push(u16::from(b' '));
    hdr.extend_from_slice(subject);
    push_ascii(&mut hdr, " (");
    hdr.extend_from_slice(trim(meta));
    hdr.push(u16::from(b')'));
    out.push(hdr);

    // Trailers say who signed, wrote or reviewed the commit: kept past the cap.
    let trailers = body_rest.iter().rev().take_while(|b| is_trailer(b)).count();
    let (prose, trailers) = body_rest.split_at(body_rest.len() - trailers);
    let keep_n = if many {
        prose.len().min(BODY_CAP)
    } else {
        prose.len()
    };
    let indent = |b: &[u16]| [&[u16::from(b' '), u16::from(b' ')][..], b].concat();
    out.extend(prose[..keep_n].iter().map(|&b| indent(b)));
    if keep_n < prose.len() {
        let mut more = Vec::new();
        push_ascii(&mut more, "  [+");
        push_usize(&mut more, prose.len() - keep_n);
        push_ascii(&mut more, " lines]");
        out.push(more);
    }
    out.extend(trailers.iter().map(|&b| indent(b)));
}

/// `Token: value`, as git reads a trailer such as `Signed-off-by: A <a@b>`.
fn is_trailer(l: &[u16]) -> bool {
    let token = l
        .iter()
        .take_while(|&&u| is_ascii_alpha(u) || is_ascii_digit(u) || u == u16::from(b'-'))
        .count();
    token > 0 && l[0] != u16::from(b'-') && starts_with_ascii(&l[token..], b": ")
}

pub(crate) fn compact_git_log(lines: Vec<Vec<u16>>) -> Vec<Vec<u16>> {
    let many = lines
        .iter()
        .filter(|l| is_commit_header(l).is_some())
        .count()
        > 1;
    let authors = collect_unique_authors(&lines);
    let one_author = (many && authors.len() == 1).then(|| authors[0].as_slice());

    let mut out = Vec::with_capacity(lines.len());
    if let Some(a) = one_author {
        let mut h = Vec::new();
        push_ascii(&mut h, "(all by ");
        h.extend_from_slice(a);
        h.push(u16::from(b')'));
        out.push(h);
    }

    let mut i = 0;
    while i < lines.len() {
        let Some((hash, rest_hdr)) = is_commit_header(&lines[i]) else {
            out.push(lines[i].clone());
            i += 1;
            continue;
        };
        let (meta, merge, meta_end) = parse_commit_meta(&lines, i + 1, one_author);
        let (body, mut p) = collect_commit_body(&lines, meta_end);
        emit_commit_block(hash, rest_hdr, &meta, &merge, &body, many, &mut out);
        while p < lines.len() && is_commit_header(&lines[p]).is_none() {
            // Only empty lines: a patch's blank context line is one space.
            if !(many && lines[p].is_empty()) {
                out.push(lines[p].clone());
            }
            p += 1;
        }
        i = p;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::compact_git_log;
    use crate::utf16::{str_from_u16_lossy, u16_from_str};

    fn run(lines: &[&str]) -> Vec<String> {
        compact_git_log(lines.iter().copied().map(u16_from_str).collect())
            .iter()
            .map(Vec::as_slice)
            .map(str_from_u16_lossy)
            .collect()
    }

    #[test]
    fn log_of_several_authors_caps_long_bodies() {
        let out = run(&[
            "commit 0123456789abcdef0123456789abcdef01234567 (HEAD -> main, origin/main)",
            "Merge: 1a2b3c4 5d6e7f8",
            "Author: Avery Example <avery@example.com>",
            "Date:   Tue Nov 17 09:15:02 2026 +1100",
            "",
            "    Merge branch 'feature/search'",
            "",
            "commit 1111111111111111111111111111111111111111",
            "Author: Blake Sample <blake@example.org>",
            "Date:   Mon Nov 2 18:04:59 2026 -0500",
            "",
            "    Add search index",
            "",
            "    First body line.",
            "    Second body line.",
            "    Third body line.",
            "    Fourth body line.",
            "    Fifth body line.",
            "",
            "commit 2222222222222222222222222222222222222222",
            "Author: Avery Example <avery@example.com>",
            "Date:   Sun Oct 25 07:00:00 2026 +0000",
            "",
            "    Fix typo",
        ]);
        assert_eq!(
            out,
            [
                "0123456789 (HEAD -> main, origin/main) merge 1a2b3c4 5d6e7f8 Merge branch 'feature/search' (2026-11-17 Avery Example)",
                "1111111111 Add search index (2026-11-02 Blake Sample)",
                "  First body line.",
                "  Second body line.",
                "  Third body line.",
                "  [+2 lines]",
                "2222222222 Fix typo (2026-10-25 Avery Example)",
            ]
        );
    }

    #[test]
    fn capped_bodies_keep_their_trailers() {
        let out = run(&[
            "commit 1111111111111111111111111111111111111111",
            "Author: Blake Sample <blake@example.org>",
            "Date:   Mon Nov 2 18:04:59 2026 -0500",
            "",
            "    Add search index",
            "",
            "    First body line.",
            "    Second body line.",
            "    Third body line.",
            "    Fourth body line.",
            "    Fifth body line.",
            "",
            "    Signed-off-by: Blake Sample <blake@example.org>",
            "    Co-authored-by: Avery Example <avery@example.com>",
            "",
            "commit 2222222222222222222222222222222222222222",
            "Author: Avery Example <avery@example.com>",
            "Date:   Sun Oct 25 07:00:00 2026 +0000",
            "",
            "    Fix typo",
            "",
            "    Reviewed-by: Casey Demo <casey@example.net>",
            "    Reviewed-by: Drew Test <drew@example.net>",
            "    Tested-by: Eden Trial <eden@example.test>",
            "    Signed-off-by: Avery Example <avery@example.com>",
            "",
            "commit 3333333333333333333333333333333333333333",
            "Author: Avery Example <avery@example.com>",
            "Date:   Sat Oct 24 07:00:00 2026 +0000",
            "",
            "    Tidy notes",
            "",
            "    Body one",
            "    Body two",
            "    Body three",
            "    -x: not a trailer",
        ]);
        assert_eq!(
            out,
            [
                "1111111111 Add search index (2026-11-02 Blake Sample)",
                "  First body line.",
                "  Second body line.",
                "  Third body line.",
                "  [+2 lines]",
                "  Signed-off-by: Blake Sample <blake@example.org>",
                "  Co-authored-by: Avery Example <avery@example.com>",
                "2222222222 Fix typo (2026-10-25 Avery Example)",
                "  Reviewed-by: Casey Demo <casey@example.net>",
                "  Reviewed-by: Drew Test <drew@example.net>",
                "  Tested-by: Eden Trial <eden@example.test>",
                "  Signed-off-by: Avery Example <avery@example.com>",
                "3333333333 Tidy notes (2026-10-24 Avery Example)",
                "  Body one",
                "  Body two",
                "  Body three",
                "  [+1 lines]",
            ]
        );
    }

    #[test]
    fn several_commits_keep_blank_patch_context_lines() {
        let patch = [
            "diff --git a/x.js b/x.js",
            "@@ -1,3 +1,3 @@",
            " a",
            " ",
            "-old",
            "+new",
            "",
        ];
        let mut input = Vec::new();
        for c in ["a", "b"] {
            let hash = c.repeat(40);
            input.extend([
                format!("commit {hash}"),
                "Author: Ada <ada@example.com>".into(),
                "Date:   Tue Nov 17 09:15:02 2026 +1100".into(),
                String::new(),
                format!("    Subject {c}"),
                String::new(),
            ]);
            input.extend(patch.map(String::from));
        }
        let refs: Vec<&str> = input.iter().map(String::as_str).collect();
        let hunk = &patch[..6];
        let mut expected = vec!["(all by Ada)", "aaaaaaaaaa Subject a (2026-11-17)"];
        expected.extend(hunk);
        expected.push("bbbbbbbbbb Subject b (2026-11-17)");
        expected.extend(hunk);
        assert_eq!(run(&refs), expected);
    }

    #[test]
    fn log_by_one_author_names_them_once_and_drops_blank_lines() {
        let out = run(&[
            "commit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "Author: Casey Demo <casey@example.net>",
            "Date:   Wed Jan 7 08:30:00 2026 +1000",
            "",
            "    Bump version",
            "",
            " Cargo.toml | 2 +-",
            " 1 file changed, 1 insertion(+), 1 deletion(-)",
            "",
            "commit bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "Author: Casey Demo <casey@example.net>",
            "Date:   Thu Dec 31 23:59:59 2025 +1000",
            "",
            "    Initial commit",
        ]);
        assert_eq!(
            out,
            [
                "(all by Casey Demo)",
                "aaaaaaaaaa Bump version (2026-01-07)",
                " Cargo.toml | 2 +-",
                " 1 file changed, 1 insertion(+), 1 deletion(-)",
                "bbbbbbbbbb Initial commit (2025-12-31)",
            ]
        );
    }

    #[test]
    fn single_commit_keeps_its_whole_body_and_unparsed_date() {
        let out = run(&[
            "commit 89abcdef0123456789abcdef0123456789abcdef (tag: v1.2.0)",
            "Author: build-robot",
            "Date:   2026-11-17 09:15:02 +1100",
            "",
            "    Release 1.2.0",
            "",
            "    - one",
            "    - two",
            "    - three",
            "    - four",
            "",
            "diff --git a/VERSION b/VERSION",
        ]);
        assert_eq!(
            out,
            [
                "89abcdef01 (tag: v1.2.0) Release 1.2.0 (2026-11-17 09:15:02 +1100 build-robot)",
                "  - one",
                "  - two",
                "  - three",
                "  - four",
                "diff --git a/VERSION b/VERSION",
            ]
        );
    }

    #[test]
    fn log_keeps_odd_authors_dates_and_empty_messages() {
        let out = run(&[
            "warning: refname 'main' is ambiguous.",
            "commit fedcba9876543210fedcba9876543210fedcba98",
            "Author: Ops Team >ops@example.test>",
            "Date:   Fri Feb 27 12:00:00 2026 +0930",
            "",
            "commit 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
            "Author: Eden Trial <eden@example.test>",
            "Date:   Tue Nov 17 noon 2026 +1100",
            "",
            "    Tidy imports",
        ]);
        assert_eq!(
            out,
            [
                "warning: refname 'main' is ambiguous.",
                "fedcba9876  (2026-02-27 Ops Team >ops@example.test>)",
                "0a1b2c3d4e Tidy imports (Tue Nov 17 noon 2026 +1100 Eden Trial)",
            ]
        );
    }

    #[test]
    fn abbreviated_hashes_are_not_commit_headers() {
        let input = [
            "commit 1a2b3c4",
            "Author: Avery Example <avery@example.com>",
            "Date:   Tue Nov 17 09:15:02 2026 +1100",
            "",
            "    Short hash",
        ];
        assert_eq!(run(&input), input);
    }
}

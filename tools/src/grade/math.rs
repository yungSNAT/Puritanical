// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Math answers: the last `ANSWER:` line against the key, by value.

use super::Verdict;
use crate::bench;
use crate::js::{self, num};
use serde_json::Value;

/// Grades the value, not the formatting: strips currency and percent marks,
/// thousands separators and a trailing unit ("2 km/h" is "2"), then
/// normalises 3.60 to 3.6.
fn norm_num(s: &str) -> String {
    let t = js::trim(s).trim_start_matches('*').trim_end_matches('*');
    let t = t.strip_prefix(['$', '\u{20ac}', '\u{a3}']).unwrap_or(t);
    let t = t.strip_prefix('+').unwrap_or(t);
    let t: String = t
        .chars()
        .filter(|&c| c != ',' && !js::is_space(c))
        .collect();
    let Some(m) = fraction(&t).or_else(|| decimal(&t)) else {
        return t.to_lowercase();
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = m.strip_prefix('-').unwrap_or(m);
    let whole = unsigned.split_once('.').map_or(digits(unsigned), |_| false);
    let point = unsigned
        .split_once('.')
        .is_some_and(|(i, f)| digits(i) && digits(f));
    if point || whole {
        return num(m.parse().expect("ASCII decimal digits"));
    }
    m.to_owned()
}

/// `/^-?\d+\/\d+/`.
fn fraction(t: &str) -> Option<&str> {
    let sign = usize::from(t.starts_with('-'));
    let a = digit_run(&t[sign..]);
    if a == 0 || !t[sign + a..].starts_with('/') {
        return None;
    }
    let b = digit_run(&t[sign + a + 1..]);
    (b > 0).then(|| &t[..sign + a + 1 + b])
}

/// `/^-?\d*\.?\d+/`.
fn decimal(t: &str) -> Option<&str> {
    let sign = usize::from(t.starts_with('-'));
    let a = digit_run(&t[sign..]);
    let rest = &t[sign + a..];
    if let Some(frac) = rest.strip_prefix('.') {
        let b = digit_run(frac);
        if b > 0 {
            return Some(&t[..sign + a + 1 + b]);
        }
    }
    (a > 0).then(|| &t[..sign + a])
}

fn digit_run(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// Exact-format compliance: the reply ends with an ANSWER line carrying the
/// bare value and nothing else (no unit, no trailing prose).
fn is_clean(raw: &str, want: &str) -> bool {
    let t = js::trim(raw).trim_start_matches('*').trim_end_matches('*');
    let want = js::trim(want);
    t == want || t.strip_prefix('+') == Some(want)
}

/// The end of `ANSWER\s*:` (any case) starting at byte `k`.
fn answer_at(line: &str, k: usize) -> Option<usize> {
    let word = line.get(k..k + 6)?;
    if !word.eq_ignore_ascii_case("answer") {
        return None;
    }
    let rest = &line[k + 6..];
    let gap = rest.find(|c| !js::is_space(c)).unwrap_or(rest.len());
    rest[gap..].starts_with(':').then_some(k + 6 + gap + 1)
}

/// `line.replace(/.*ANSWER\s*:/i, '')`: from the leftmost start, `.*` takes
/// the last ANSWER it can reach without crossing a line terminator.
fn after_answer(line: &str) -> Option<String> {
    let starts = line.char_indices().map(|(i, _)| i);
    for s in starts {
        let stop = line[s..]
            .find(bench::is_line_end)
            .map_or(line.len(), |n| s + n);
        let found = line[s..stop]
            .char_indices()
            .map(|(i, _)| s + i)
            .filter_map(|k| answer_at(line, k))
            .next_back();
        if let Some(end) = found {
            return Some(format!("{}{}", &line[..s], &line[end..]));
        }
    }
    None
}

pub(super) fn grade_math(item: &Value, answer: &str) -> Verdict {
    let trimmed = js::trim(answer);
    let Some(raw) = trimmed.split('\n').rev().find_map(after_answer) else {
        return Verdict {
            pass: false,
            clean: false,
            why: "no ANSWER line".into(),
        };
    };
    let want_raw = js::string(item.get("answer"));
    let (got, want) = (norm_num(&raw), norm_num(&want_raw));
    let pass = got == want;
    Verdict {
        pass,
        clean: is_clean(&raw, &want_raw),
        why: if pass {
            String::new()
        } else {
            format!(
                "got {got} want {want}  [raw: {}]",
                js::slice(js::trim(&raw), 40)
            )
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_are_graded_by_value() {
        for (raw, want) in [
            ("3.60", "3.6"),
            (" **$1,234.50** ", "1234.5"),
            ("€5", "5"),
            ("+7", "7"),
            ("-0", "0"),
            ("007", "7"),
            ("2 km/h", "2"),
            ("3/4 cup", "3/4"),
            (".5", ".5"),
            ("12.", "12"),
            ("1.2.3", "1.2"),
            ("-.5x", "-.5"),
            ("Yes", "yes"),
            ("-", "-"),
            ("5/x", "5"),
        ] {
            assert_eq!(norm_num(raw), want, "{raw}");
        }
        assert!(is_clean("**6**", "6") && is_clean("+6", "6") && !is_clean("6 hours", "6"));
    }

    #[test]
    fn the_last_answer_line_is_graded() {
        let item = json!({ "answer": "6" });
        let v = grade_math(&item, "Working.\nANSWER: 5\nso, answer: 6\n");
        assert!(v.pass && v.clean && v.why.is_empty());
        let v = grade_math(&item, "Answer : 6 hours");
        assert!(v.pass && !v.clean);
        let v = grade_math(&item, "ANSWER: 7");
        assert_eq!(v.why, "got 7 want 6  [raw: 7]");
        let v = grade_math(&item, "no line");
        assert!(!v.pass && !v.clean && v.why == "no ANSWER line");
        assert_eq!(after_answer("x ANSWER: a ANSWER:b").as_deref(), Some("b"));
        assert_eq!(after_answer("x\rANSWER:b").as_deref(), Some("x\rb"));
        assert_eq!(after_answer("ANSWER\r\n :b").as_deref(), Some("b"));
        assert_eq!(after_answer("ANSWERS: b"), None);
        assert_eq!(after_answer("é"), None);
    }
}

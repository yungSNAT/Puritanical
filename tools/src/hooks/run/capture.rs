// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Bounded stream capture for the wrapped command runner, matching
//! `createStreamCapture` in `hooks/puritanical-run.js` byte-for-byte.

use crate::hooks::compress::{Limits, utf16_len};
use puritanical_core::compress::{MAX_SALVAGED, salvage_line};
use puritanical_core::utf16::{safe_prefix, safe_suffix};
use std::io::Read;

pub const MAX_CAPTURE_BYTES: usize = 4 * 1024 * 1024;
pub const WINDOW_BYTES: usize = 64 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug)]
pub enum CapturedStream {
    Full(Vec<u8>),
    Overflow { text: String, total_bytes: usize },
}

impl Default for CapturedStream {
    fn default() -> Self {
        Self::Full(Vec::new())
    }
}

pub struct StreamCapture<F> {
    max_bytes: usize,
    window_bytes: usize,
    head_lines: usize,
    on_spill: F,
    overflowed: bool,
    chunks: Vec<u8>,
    total_bytes: usize,
    newlines: usize,
    last_byte: u8,
    head_buf: Vec<u8>,
    tail_buf: Vec<u8>,
    line_buf: Vec<u8>,
    line_idx: usize,
    salvaged: Vec<(usize, String)>,
    spill_path: Option<String>,
    spilled_bytes: usize,
}

impl<F> StreamCapture<F>
where
    F: FnMut(&[u8]) -> Option<String>,
{
    #[must_use]
    pub fn new(max_bytes: usize, window_bytes: usize, head_lines: usize, on_spill: F) -> Self {
        Self {
            max_bytes,
            window_bytes,
            head_lines,
            on_spill,
            overflowed: false,
            chunks: Vec::new(),
            total_bytes: 0,
            newlines: 0,
            last_byte: 0,
            head_buf: Vec::new(),
            tail_buf: Vec::new(),
            line_buf: Vec::new(),
            line_idx: 0,
            salvaged: Vec::new(),
            spill_path: None,
            spilled_bytes: 0,
        }
    }

    pub fn push(&mut self, buf: &[u8]) {
        if buf.is_empty() {
            return;
        }
        if !self.overflowed {
            if self.total_bytes.saturating_add(buf.len()) <= self.max_bytes {
                self.chunks.extend_from_slice(buf);
                self.total_bytes += buf.len();
                return;
            }
            let need = self.max_bytes.saturating_sub(self.total_bytes);
            let mut prefix = std::mem::take(&mut self.chunks);
            prefix.extend_from_slice(&buf[..need]);
            self.total_bytes = 0;
            self.overflowed = true;
            if let Some(path) = (self.on_spill)(&prefix) {
                self.spilled_bytes = prefix.len();
                self.spill_path = Some(path);
            }
            if !prefix.is_empty() {
                self.feed_stream(&prefix);
            }
            if need < buf.len() {
                self.feed_stream(&buf[need..]);
            }
            return;
        }
        self.feed_stream(buf);
    }

    pub fn read_all(&mut self, mut reader: impl Read) {
        let mut buf = vec![0u8; READ_CHUNK_BYTES];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.push(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }

    #[must_use]
    pub fn finish(self, limits: Limits) -> CapturedStream {
        if !self.overflowed {
            return CapturedStream::Full(self.chunks);
        }
        let total_bytes = self.total_bytes;
        let text = format_overflow(&self, limits);
        CapturedStream::Overflow { text, total_bytes }
    }

    fn feed_stream(&mut self, slice: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(slice.len());
        self.last_byte = slice[slice.len() - 1];
        self.push_head(slice);
        self.push_tail(slice);
        self.scan_lines(slice);
    }

    fn push_head(&mut self, slice: &[u8]) {
        if self.head_buf.len() < self.window_bytes {
            let take = (self.window_bytes - self.head_buf.len()).min(slice.len());
            self.head_buf.extend_from_slice(&slice[..take]);
        }
    }

    fn push_tail(&mut self, slice: &[u8]) {
        let start = slice.len().saturating_sub(self.window_bytes);
        let tail = &slice[start..];
        let keep_old = self.window_bytes.saturating_sub(tail.len());
        if self.tail_buf.len() > keep_old {
            let drop_n = self.tail_buf.len() - keep_old;
            self.tail_buf.drain(..drop_n);
        }
        self.tail_buf.extend_from_slice(tail);
    }

    fn append_line_fragment(&mut self, slice: &[u8]) {
        let room = MAX_LINE_BYTES.saturating_sub(self.line_buf.len());
        let take = room.min(slice.len());
        self.line_buf.extend_from_slice(&slice[..take]);
    }

    fn finish_scanned_line(&mut self) {
        if self.line_idx >= self.head_lines && self.salvaged.len() < MAX_SALVAGED {
            let line = String::from_utf8_lossy(&self.line_buf);
            let units: Vec<u16> = line.encode_utf16().collect();
            if let Some(kept) = salvage_line(&units) {
                self.salvaged
                    .push((self.line_idx, String::from_utf16_lossy(&kept)));
            }
        }
        self.line_buf.clear();
        self.line_idx += 1;
    }

    fn scan_lines(&mut self, slice: &[u8]) {
        let mut pos = 0;
        while pos < slice.len() {
            let need_text = self.line_idx >= self.head_lines && self.salvaged.len() < MAX_SALVAGED;
            let Some(rel) = slice[pos..].iter().position(|&b| b == b'\n') else {
                if need_text {
                    self.append_line_fragment(&slice[pos..]);
                }
                break;
            };
            let nl = pos + rel;
            if need_text {
                self.append_line_fragment(&slice[pos..nl]);
            }
            self.newlines += 1;
            self.finish_scanned_line();
            pos = nl + 1;
        }
    }
}

fn format_commas(n: usize) -> String {
    let digits = n.to_string();
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(b));
    }
    out
}

fn prefix_u16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(safe_prefix(&units, max_units))
}

fn suffix_u16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(safe_suffix(&units, max_units))
}

fn extract_head_lines(
    head_text: &str,
    head_bytes: usize,
    total_bytes: usize,
    limits: Limits,
) -> Vec<String> {
    let mut parts: Vec<&str> = head_text.split('\n').collect();
    if head_bytes < total_bytes && parts.len() > 1 {
        parts.pop();
    }
    let mut kept: Vec<String> = parts
        .into_iter()
        .take(limits.head_lines)
        .map(str::to_string)
        .collect();
    if kept.len() == 1 && head_bytes < total_bytes {
        kept[0] = prefix_u16(&kept[0], limits.max_chars / 2);
    }
    kept
}

fn extract_tail_lines(
    tail_text: &str,
    tail_len: usize,
    total_bytes: usize,
    last_byte: u8,
    limits: Limits,
) -> Vec<String> {
    let owned;
    let mut t = if total_bytes > tail_len {
        if let Some(nl) = tail_text.find('\n') {
            &tail_text[nl + 1..]
        } else {
            owned = suffix_u16(tail_text, limits.max_chars / 2);
            owned.as_str()
        }
    } else {
        tail_text
    };
    if last_byte == b'\n'
        && let Some(stripped) = t.strip_suffix('\n')
    {
        t = stripped;
    }
    let parts: Vec<&str> = t.split('\n').collect();
    let keep = limits.tail_lines.min(parts.len());
    parts[parts.len() - keep..]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

fn format_spill_note<F>(state: &StreamCapture<F>) -> String {
    state.spill_path.as_ref().map_or_else(String::new, |p| {
        format!(
            " First {} bytes saved to {p} (grep it, do not re-run)",
            format_commas(state.spilled_bytes)
        )
    })
}

fn format_salvage_note(count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    let suffix = if count == MAX_SALVAGED {
        "lines (limit)"
    } else {
        "line(s) below"
    };
    format!(", and {count} error-like {suffix}")
}

fn format_few_lines(
    head_text: &str,
    tail_text: &str,
    total_bytes: usize,
    spill_note: &str,
    limits: Limits,
) -> String {
    let keep = limits.max_chars / 2;
    format!(
        "{}\n... [puritanical: streamed {} bytes, kept head and tail.{spill_note}] ...\n{}",
        prefix_u16(head_text, keep),
        format_commas(total_bytes),
        suffix_u16(tail_text, keep),
    )
}

fn format_overflow<F>(state: &StreamCapture<F>, limits: Limits) -> String {
    let total_lines = state.newlines + usize::from(state.last_byte != b'\n');
    let head_text = String::from_utf8_lossy(&state.head_buf);
    let tail_text = String::from_utf8_lossy(&state.tail_buf);
    let spill_note = format_spill_note(state);
    if total_lines <= limits.head_lines.saturating_add(limits.tail_lines) {
        return format_few_lines(
            &head_text,
            &tail_text,
            state.total_bytes,
            &spill_note,
            limits,
        );
    }
    let head_parts =
        extract_head_lines(&head_text, state.head_buf.len(), state.total_bytes, limits);
    let tail_parts = extract_tail_lines(
        &tail_text,
        state.tail_buf.len(),
        state.total_bytes,
        state.last_byte,
        limits,
    );
    let tail_start = total_lines.saturating_sub(tail_parts.len());
    let kept_salvaged: Vec<&str> = state
        .salvaged
        .iter()
        .filter(|(idx, _)| *idx < tail_start)
        .map(|(_, line)| line.as_str())
        .collect();
    let salvage_note = format_salvage_note(kept_salvaged.len());
    let marker = format!(
        "... [puritanical: streamed {} bytes ({} lines), kept first {}, last {}{salvage_note}.{spill_note}] ...",
        format_commas(state.total_bytes),
        format_commas(total_lines),
        head_parts.len(),
        tail_parts.len(),
    );
    let mut lines: Vec<&str> =
        Vec::with_capacity(head_parts.len() + 1 + kept_salvaged.len() + tail_parts.len());
    lines.extend(head_parts.iter().map(String::as_str));
    lines.push(&marker);
    lines.extend(kept_salvaged);
    lines.extend(tail_parts.iter().map(String::as_str));
    let mut out = lines.join("\n");
    if state.last_byte == b'\n' {
        out.push('\n');
    }
    out
}

#[must_use]
pub fn overflow_saved(total_bytes: usize, out: &str) -> usize {
    total_bytes.saturating_sub(utf16_len(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;
    use std::io::Cursor;

    #[test]
    fn keeps_full_stream_at_or_below_limit_and_handles_empty_chunks() {
        let mut cap = StreamCapture::new(8, 16, 2, |_| Some("unused".to_string()));
        cap.push(b"");
        cap.push(b"abcd");
        cap.push(b"efgh");
        match cap.finish(Limits::default()) {
            CapturedStream::Full(bytes) => assert_eq!(bytes, b"abcdefgh"),
            CapturedStream::Overflow { .. } => panic!("expected full capture at exact limit"),
        }
    }

    #[test]
    fn overflows_multiline_with_salvage_limit_tail_dedup_and_spill_note() {
        let mut spilled = Vec::new();
        let limits = Limits {
            max_chars: 120,
            head_lines: 2,
            tail_lines: 2,
        };
        let mut cap = StreamCapture::new(64, 64, limits.head_lines, |prefix| {
            spilled = prefix.to_vec();
            Some("/tmp/Bash-abc123456789.txt".to_string())
        });
        let mut data = String::from("head-0\nhead-1\n");
        for i in 0..14 {
            let _ = writeln!(data, "Error: failure number {i} in middle");
        }
        for i in 0..40 {
            let _ = writeln!(data, "filler line {i} {}", "x".repeat(40));
        }
        data.push_str("tail-0\ntail-1 error\n");
        cap.read_all(Cursor::new(data.as_bytes()));
        let CapturedStream::Overflow { text, total_bytes } = cap.finish(limits) else {
            panic!("expected overflow");
        };
        assert_eq!(spilled.len(), 64);
        assert_eq!(total_bytes, data.len());
        assert!(text.starts_with("head-0\nhead-1\n... [puritanical: streamed "));
        assert!(text.contains("12 error-like lines (limit)"));
        assert!(text.contains("First 64 bytes saved to /tmp/Bash-abc123456789.txt"));
        assert!(text.ends_with("tail-0\ntail-1 error\n"));
        assert!(overflow_saved(total_bytes, &text) > 0);
    }

    #[test]
    fn overflows_giant_single_line_and_few_lines_without_unbounded_growth() {
        let limits = Limits {
            max_chars: 20,
            head_lines: 2,
            tail_lines: 2,
        };
        let mut cap = StreamCapture::new(32, 32, limits.head_lines, |_| None);
        let payload = format!("HEAD{}TAIL\n", "x".repeat(5000));
        cap.push(payload.as_bytes());
        let CapturedStream::Overflow { text, total_bytes } = cap.finish(limits) else {
            panic!("expected overflow");
        };
        assert_eq!(total_bytes, payload.len());
        assert!(text.starts_with(
            "HEADxxxxxx\n... [puritanical: streamed 5,009 bytes, kept head and tail.] ...\n"
        ));
        assert!(text.ends_with("xxxxxTAIL\n"));
    }

    #[test]
    fn handles_multiline_with_giant_first_and_last_lines_and_no_trailing_newline() {
        let limits = Limits {
            max_chars: 20,
            head_lines: 1,
            tail_lines: 1,
        };
        let mut cap = StreamCapture::new(32, 32, limits.head_lines, |_| None);
        let payload = format!(
            "{}\n{}\nWarning: mid\n{}",
            "A".repeat(40),
            "B".repeat(5000),
            "Z".repeat(40),
        );
        cap.push(payload.as_bytes());
        let CapturedStream::Overflow { text, .. } = cap.finish(limits) else {
            panic!("expected overflow");
        };
        assert!(text.starts_with("AAAAAAAAAA\n... [puritanical: streamed "));
        assert!(text.contains("1 error-like line(s) below."));
        assert!(text.contains("\nWarning: mid\n"));
        assert!(text.ends_with("\nZZZZZZZZZZ"));
    }

    #[test]
    fn excludes_salvaged_line_that_falls_inside_tail_and_formats_commas() {
        assert_eq!(format_commas(999), "999");
        assert_eq!(format_commas(1_000), "1,000");
        assert_eq!(format_commas(1_234_567), "1,234,567");
        let limits = Limits {
            max_chars: 200,
            head_lines: 1,
            tail_lines: 2,
        };
        let mut cap = StreamCapture::new(16, 128, limits.head_lines, |_| None);
        let payload = b"h0\nok-1\nok-2\nError: in-tail\ntail-last\n";
        cap.push(payload);
        cap.push(b"");
        let CapturedStream::Overflow { text, .. } = cap.finish(limits) else {
            panic!("expected overflow");
        };
        assert!(!text.contains("error-like"));
        assert_eq!(text.matches("Error: in-tail").count(), 1);
    }

    #[test]
    fn retries_eintr_and_drains_small_tail_chunks_on_few_lines_boundary() {
        struct FlakyReader<'a> {
            chunks: &'a [&'a [u8]],
            idx: usize,
            interrupted: bool,
            fail_end: bool,
        }
        impl Read for FlakyReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "eintr",
                    ));
                }
                if let Some(&chunk) = self.chunks.get(self.idx) {
                    self.idx += 1;
                    buf[..chunk.len()].copy_from_slice(chunk);
                    return Ok(chunk.len());
                }
                if self.fail_end {
                    return Err(std::io::Error::other("broken pipe"));
                }
                Ok(0)
            }
        }
        let limits = Limits {
            max_chars: 1,
            head_lines: 1,
            tail_lines: 1,
        };
        let mut cap = StreamCapture::new(8, 12, limits.head_lines, |_| None);
        let reader = FlakyReader {
            chunks: &[b"line-one-aaa", b"\nline-two-bb", b"b\n"],
            idx: 0,
            interrupted: false,
            fail_end: true,
        };
        cap.read_all(reader);
        let CapturedStream::Overflow { text, total_bytes } = cap.finish(limits) else {
            panic!("expected overflow");
        };
        assert_eq!(total_bytes, 26);
        assert!(text.contains("kept head and tail."));
        assert!(text.ends_with("...\n"));
    }

    #[test]
    fn exact_window_fit_zero_tail_lines_and_default_stream() {
        let full_win_limits = Limits {
            max_chars: 10,
            head_lines: 3,
            tail_lines: 3,
        };
        let mut cap2 = StreamCapture::new(8, 64, 3, |_| None);
        cap2.push(b"long-head-line-1234\nh1\nh2\nm1\nt1\nt2\nt3");
        let CapturedStream::Overflow { text: t2, .. } = cap2.finish(full_win_limits) else {
            panic!("expected overflow");
        };
        assert!(t2.starts_with("long-head-line-1234\nh1\nh2\n"));
        assert!(t2.ends_with("t1\nt2\nt3"));

        // Exact window fit where head_lines == parts.len() - 1 (kills `<` -> `<=` on head_bytes)
        // and tail_lines covers all lines (kills `>` -> `>=` on total_bytes > tail_len).
        assert_eq!(
            extract_head_lines(
                "a\nb",
                3,
                3,
                Limits {
                    max_chars: 10,
                    head_lines: 2,
                    tail_lines: 1
                }
            ),
            vec!["a", "b"]
        );
        assert_eq!(
            extract_tail_lines(
                "a\nb\nc",
                5,
                5,
                b'c',
                Limits {
                    max_chars: 10,
                    head_lines: 1,
                    tail_lines: 3
                }
            ),
            vec!["a", "b", "c"]
        );
    }

    #[test]
    fn zero_tail_lines_zero_max_bytes_and_default_stream() {
        let mut cap0 = StreamCapture::new(0, 16, 1, |_| None);
        cap0.push(b"a\nb\nc\n");
        assert!(matches!(
            cap0.finish(Limits {
                max_chars: 10,
                head_lines: 1,
                tail_lines: 1
            }),
            CapturedStream::Overflow { .. }
        ));

        let mut cap3 = StreamCapture::new(4, 64, 1, |_| None);
        cap3.push(b"h0\nm1\nm2\n");
        let CapturedStream::Overflow { text: t3, .. } = cap3.finish(Limits {
            max_chars: 100,
            head_lines: 1,
            tail_lines: 0,
        }) else {
            panic!("expected overflow");
        };
        assert!(t3.contains("kept first 1, last 0."));
        match CapturedStream::default() {
            CapturedStream::Full(bytes) => assert_eq!(bytes, Vec::<u8>::new()),
            CapturedStream::Overflow { .. } => panic!("expected default Full"),
        }
    }
}

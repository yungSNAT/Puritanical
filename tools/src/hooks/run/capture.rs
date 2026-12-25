// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Bounded stream capture for the wrapped command runner, matching
//! `createStreamCapture` in `hooks/puritanical-run.js` byte-for-byte.

use crate::hooks::compress::{Limits, utf16_len};
use puritanical_core::compress::{MAX_SALVAGED, salvage_line};
use puritanical_core::utf16::{safe_prefix, safe_suffix};
use std::io::Read;

pub const MAX_CAPTURE_BYTES: usize = 4_194_304;
pub const WINDOW_BYTES: usize = 65_536;
const MAX_LINE_BYTES: usize = 4_096;
const READ_CHUNK_BYTES: usize = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub enum CapturedStream {
    Full(Vec<u8>),
    Overflow { text: String, total_bytes: usize },
}

#[cfg(test)]
impl CapturedStream {
    pub(crate) fn into_overflow(self) -> Option<(String, usize)> {
        match self {
            Self::Full(_) => None,
            Self::Overflow { text, total_bytes } => Some((text, total_bytes)),
        }
    }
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
            self.feed_stream(&buf[need..]);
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
        let room = self.window_bytes.saturating_sub(self.head_buf.len());
        let take = room.min(slice.len());
        self.head_buf.extend_from_slice(&slice[..take]);
    }

    fn push_tail(&mut self, slice: &[u8]) {
        let start = slice.len().saturating_sub(self.window_bytes);
        let tail = &slice[start..];
        let keep_old = self.window_bytes.saturating_sub(tail.len());
        let drop_n = self.tail_buf.len().saturating_sub(keep_old);
        self.tail_buf.drain(..drop_n);
        self.tail_buf.extend_from_slice(tail);
    }

    fn want_salvage(&self) -> bool {
        self.line_idx >= self.head_lines && self.salvaged.len() < MAX_SALVAGED
    }

    fn append_line_fragment(&mut self, slice: &[u8]) {
        let room = MAX_LINE_BYTES.saturating_sub(self.line_buf.len());
        let take = room.min(slice.len());
        self.line_buf.extend_from_slice(&slice[..take]);
    }

    fn finish_scanned_line(&mut self) {
        if self.want_salvage() {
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
        for part in slice.split_inclusive(|&b| b == b'\n') {
            if let Some(line) = part.strip_suffix(b"\n") {
                if self.want_salvage() {
                    self.append_line_fragment(line);
                }
                self.newlines += 1;
                self.finish_scanned_line();
            } else if self.want_salvage() {
                self.append_line_fragment(part);
            }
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
#[path = "capture_tests.rs"]
mod tests;

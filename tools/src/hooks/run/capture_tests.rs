// SPDX-License-Identifier: Apache-2.0 AND MIT

use super::*;
use std::fmt::Write as _;
use std::io::Cursor;

#[test]
fn keeps_full_stream_at_or_below_limit_and_handles_empty_chunks() {
    assert_eq!(MAX_CAPTURE_BYTES, 4_194_304);
    assert_eq!(WINDOW_BYTES, 65_536);
    assert_eq!(READ_CHUNK_BYTES, 65_536);

    let mut cap = StreamCapture::new(8, 16, 2, |_| Some("unused".to_string()));
    cap.push(b"");
    cap.push(b"abcd");
    cap.push(b"efgh");
    let res = cap.finish(Limits::default());
    assert_eq!(res, CapturedStream::Full(b"abcdefgh".to_vec()));
    assert!(res.into_overflow().is_none());

    // Multi-chunk push crossing max_bytes after non-zero total_bytes kills += -> *= on total_bytes.
    let mut cap_over = StreamCapture::new(8, 16, 2, |_| None);
    cap_over.push(b"abcd");
    cap_over.push(b"efgh");
    cap_over.push(b"i");
    let (_, total_bytes) = cap_over.finish(Limits::default()).into_overflow().unwrap();
    assert_eq!(total_bytes, 9);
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
    let mut data = String::from("Error: head-0\nhead-1\n");
    for i in 0..14 {
        let _ = writeln!(data, "Error: failure number {i} in middle");
    }
    for i in 0..40 {
        let _ = writeln!(data, "filler line {i} {}", "x".repeat(40));
    }
    data.push_str("tail-0\ntail-1 error\n");
    cap.read_all(Cursor::new(data.as_bytes()));
    let (text, total_bytes) = cap.finish(limits).into_overflow().unwrap();
    assert_eq!(spilled.len(), 64);
    assert_eq!(total_bytes, data.len());
    assert!(text.starts_with("Error: head-0\nhead-1\n... [puritanical: streamed "));
    assert_eq!(text.matches("Error: head-0").count(), 1);
    assert!(text.contains("Error: failure number 0 in middle"));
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
    let (text, total_bytes) = cap.finish(limits).into_overflow().unwrap();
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
    let (text, _) = cap.finish(limits).into_overflow().unwrap();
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
    let (text, _) = cap.finish(limits).into_overflow().unwrap();
    assert!(!text.contains("error-like"));
    assert_eq!(text.matches("Error: in-tail").count(), 1);
}

#[test]
fn retries_eintr_and_drains_small_tail_chunks_on_few_lines_boundary() {
    struct FlakyReader<'a> {
        chunks: &'a [&'a [u8]],
        idx: usize,
        interrupted: bool,
        errored: bool,
        calls: &'a mut usize,
    }
    impl Read for FlakyReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            *self.calls += 1;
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
            if !self.errored {
                self.errored = true;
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
    let mut calls = 0usize;
    let mut cap = StreamCapture::new(8, 12, limits.head_lines, |_| None);
    let mut reader = FlakyReader {
        chunks: &[b"line-one-aaa", b"\nline-two-bb", b"b\n"],
        idx: 0,
        interrupted: false,
        errored: false,
        calls: &mut calls,
    };
    cap.read_all(&mut reader);
    assert_eq!(reader.read(&mut [0u8; 1]).unwrap(), 0);
    assert_eq!(calls, 6);
    let (text, total_bytes) = cap.finish(limits).into_overflow().unwrap();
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
    let (t2, _) = cap2.finish(full_win_limits).into_overflow().unwrap();
    assert!(t2.starts_with("long-head-line-1234\nh1\nh2\n"));
    assert!(t2.ends_with("t1\nt2\nt3"));
}

#[test]
fn extract_head_and_tail_boundary_cases() {
    let lim = |max_chars, head_lines, tail_lines| Limits {
        max_chars,
        head_lines,
        tail_lines,
    };
    assert_eq!(
        extract_head_lines("a\nb", 3, 3, lim(10, 2, 1)),
        vec!["a", "b"]
    );
    assert_eq!(
        extract_head_lines("h0\npartial", 10, 20, lim(100, 5, 1)),
        vec!["h0"]
    );
    assert_eq!(
        extract_head_lines("0123456789abcdef", 16, 16, lim(8, 1, 1)),
        vec!["0123456789abcdef"]
    );
    assert_eq!(
        extract_head_lines("0123456789abcdef\nh1\npartial", 27, 40, lim(8, 2, 1)),
        vec!["0123456789abcdef", "h1"]
    );
    assert_eq!(
        extract_tail_lines("a\nb\nc", 5, 5, b'c', lim(10, 1, 3)),
        vec!["a", "b", "c"]
    );
    assert_eq!(
        extract_tail_lines("ab\ncd\nef", 8, 20, b'f', lim(100, 1, 5)),
        vec!["cd", "ef"]
    );
}

#[test]
fn zero_tail_lines_zero_max_bytes_and_default_stream() {
    let mut cap0 = StreamCapture::new(0, 16, 1, |_| None);
    cap0.push(b"a\nb\nc\n");
    assert!(
        cap0.finish(Limits {
            max_chars: 10,
            head_lines: 1,
            tail_lines: 1
        })
        .into_overflow()
        .is_some()
    );

    let mut cap3 = StreamCapture::new(4, 64, 1, |_| None);
    cap3.push(b"h0\nm1\nm2\n");
    let (t3, _) = cap3
        .finish(Limits {
            max_chars: 100,
            head_lines: 1,
            tail_lines: 0,
        })
        .into_overflow()
        .unwrap();
    assert!(t3.contains("kept first 1, last 0."));
    assert_eq!(CapturedStream::default(), CapturedStream::Full(Vec::new()));
}

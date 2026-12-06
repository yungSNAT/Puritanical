use super::{
    ARG0, ARG1, ARG2, MAX_CACHED_U16, arg_buf, bound_for_opencode_u16, compress_u16,
    contains_credential_u16, duplicate_marker_u16, env_assign_end_u16, filter_command_u16,
    filter_sections_u16, is_old_statusline_u16, is_owned_statusline_u16, kinds_for_u16,
    minify_json_u16, requested_mode_u16, result_ptr, salvage_line_u16, scrub_u16, split_nul,
    unsafe_tool_name_u16, wrappable_u16,
};
use crate::utf16::{str_from_u16_lossy, u16_from_str};

fn write_slot_u16(slot: u32, units: &[u16]) {
    let ptr = arg_buf(slot, units.len());
    assert!(!ptr.is_null());
    if !units.is_empty() {
        // SAFETY: `arg_buf(slot, units.len())` sized the slot buffer to `units.len()` `u16` elements
        // and returned its writable linear pointer; no other reference into that slot is active.
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, units.len()) };
        dst.copy_from_slice(units);
    }
}

fn write_slot(slot: u32, s: &str) {
    write_slot_u16(slot, &u16_from_str(s));
}

fn read_result_opt(len: isize) -> Option<String> {
    if len < 0 {
        return None;
    }
    let n = usize::try_from(len).expect("non-negative result length");
    let ptr = result_ptr();
    assert!(!ptr.is_null());
    // SAFETY: `store_result` populated `RESULT` with `n` `u16` elements and no ABI call mutates
    // `RESULT` while this slice is read.
    let slice = unsafe { std::slice::from_raw_parts(ptr, n) };
    Some(str_from_u16_lossy(slice))
}

#[test]
fn arg_buf_manages_slots_and_capacity_cache() {
    // Slots 0, 1, 2 and fallback slots > 2 resize independently.
    write_slot(0, "alpha");
    write_slot(1, "beta");
    write_slot(2, "gamma");
    ARG0.with(|c| assert_eq!(str_from_u16_lossy(&c.borrow()), "alpha"));
    ARG1.with(|c| assert_eq!(str_from_u16_lossy(&c.borrow()), "beta"));
    ARG2.with(|c| assert_eq!(str_from_u16_lossy(&c.borrow()), "gamma"));

    write_slot(9, "slot9-reuses-arg2");
    ARG2.with(|c| assert_eq!(str_from_u16_lossy(&c.borrow()), "slot9-reuses-arg2"));

    // Grow below MAX_CACHED_U16, then shrink: buffer is cached and cleared on return_slot.
    let p_big = arg_buf(0, 256);
    assert!(!p_big.is_null());
    let p_small = arg_buf(0, 4);
    assert_eq!(p_big, p_small);
    write_slot(0, "Bash");
    assert_eq!(unsafe_tool_name_u16(), 0);
    ARG0.with(|c| {
        let buf = c.borrow();
        assert!(buf.is_empty());
        assert!(buf.capacity() >= 256);
    });

    // Exact MAX_CACHED_U16 boundary stays cached.
    let _ = arg_buf(0, MAX_CACHED_U16);
    assert_eq!(unsafe_tool_name_u16(), 0);
    ARG0.with(|c| assert!(c.borrow().capacity() >= MAX_CACHED_U16));

    // Buffers exceeding MAX_CACHED_U16 are dropped instead of cached.
    let _ = arg_buf(0, MAX_CACHED_U16 + 1);
    assert_eq!(unsafe_tool_name_u16(), 0);
    ARG0.with(|c| assert_eq!(c.borrow().capacity(), 0));

    // Slot can still allocate cleanly after dropping an oversized buffer.
    write_slot(0, "read_file");
    assert_eq!(unsafe_tool_name_u16(), 1);
}

#[test]
fn split_nul_handles_empty_trailing_and_unterminated_lists() {
    assert!(split_nul(&[]).is_empty());
    assert_eq!(split_nul(&[0]), vec![&[][..]]);
    let with_trailing = u16_from_str("Prose: Laconic\0Output Format\0");
    assert_eq!(
        split_nul(&with_trailing),
        vec![
            u16_from_str("Prose: Laconic"),
            u16_from_str("Output Format")
        ]
    );
    let without_trailing = u16_from_str("Code Rules\0");
    let no_nul = &without_trailing[..without_trailing.len() - 1];
    assert_eq!(split_nul(no_nul), vec![u16_from_str("Code Rules")]);
}

#[test]
fn requested_mode_u16_maps_none_off_and_on() {
    write_slot(0, "");
    assert_eq!(requested_mode_u16(), -1);
    write_slot(0, "everyday prose");
    assert_eq!(requested_mode_u16(), -1);
    write_slot(0, "puritanical off");
    assert_eq!(requested_mode_u16(), 0);
    write_slot(0, "puritanical on");
    assert_eq!(requested_mode_u16(), 1);
}

#[test]
fn filter_sections_u16_handles_defaults_custom_headings_and_empty_results() {
    let doc = "Pre\n## Prose: Laconic\nprose\n## Code Rules\ncode\n## Custom\ncustom\n";

    // Both enabled: unchanged (-1).
    write_slot(0, doc);
    assert_eq!(filter_sections_u16(1, 1, 0, 0), -1);

    // Default headings: drop prose only.
    write_slot(0, doc);
    assert_eq!(
        read_result_opt(filter_sections_u16(0, 1, 0, 0)).as_deref(),
        Some("Pre\n## Code Rules\ncode\n## Custom\ncustom\n")
    );

    // Default headings: drop code only.
    write_slot(0, doc);
    assert_eq!(
        read_result_opt(filter_sections_u16(1, 0, 0, 0)).as_deref(),
        Some("Pre\n## Prose: Laconic\nprose\n## Custom\ncustom\n")
    );

    // Custom headings in slots 1 & 2 (trailing NUL + non-trailing NUL + empty heading list).
    write_slot(0, "Pre\n## P\nbody\n## K\nkeep");
    write_slot(1, "P\0");
    write_slot(2, "K");
    assert_eq!(
        read_result_opt(filter_sections_u16(0, 1, 1, 1)).as_deref(),
        Some("Pre\n## K\nkeep")
    );

    // Empty heading list in slot 1 (split_nul empty slice) and single trailing NUL in slot 2.
    write_slot(0, "Pre\n##   \nblank");
    write_slot(1, "");
    write_slot(2, "\0");
    assert_eq!(
        read_result_opt(filter_sections_u16(0, 0, 1, 1)).as_deref(),
        Some("Pre\n")
    );

    // Dropping the entire document yields length 0 and valid result_ptr().
    write_slot(0, "## P\nonly");
    write_slot(1, "P\0");
    assert_eq!(
        read_result_opt(filter_sections_u16(0, 1, 1, 0)).as_deref(),
        Some("")
    );
}

#[test]
fn statusline_tool_name_and_credential_predicates() {
    write_slot(0, "bash \"/x/chisle-statusline.sh\"");
    assert_eq!(is_old_statusline_u16(), 1);
    write_slot(0, "bash \"/x/puritanical-statusline.sh\"");
    assert_eq!(is_old_statusline_u16(), 0);

    write_slot(0, "bash \"/x/puritanical-statusline.sh\"");
    assert_eq!(is_owned_statusline_u16(), 1);
    write_slot(0, "bash \"/x/chisle-statusline.sh\"");
    assert_eq!(is_owned_statusline_u16(), 1);
    write_slot(0, "echo hi");
    assert_eq!(is_owned_statusline_u16(), 0);

    write_slot(0, "read_file");
    assert_eq!(unsafe_tool_name_u16(), 1);
    write_slot(0, "Bash");
    assert_eq!(unsafe_tool_name_u16(), 0);

    write_slot(0, &format!("github_pat_{}", "a".repeat(22)));
    assert_eq!(contains_credential_u16(), 1);
    write_slot(0, "safe text");
    assert_eq!(contains_credential_u16(), 0);
}

#[test]
fn salvage_minify_scrub_and_duplicate_marker() {
    write_slot(0, "all good");
    assert_eq!(salvage_line_u16(), -1);
    write_slot(0, "Error: connection failed");
    assert_eq!(
        read_result_opt(salvage_line_u16()).as_deref(),
        Some("Error: connection failed")
    );

    write_slot(0, "not json");
    assert_eq!(minify_json_u16(), -1);
    write_slot(0, "{\"a\":1}");
    assert_eq!(minify_json_u16(), -1);
    write_slot(0, "{\n  \"a\": 1,\n  \"b\": [2, 3]\n}");
    assert_eq!(
        read_result_opt(minify_json_u16()).as_deref(),
        Some("{\"a\":1,\"b\":[2,3]}")
    );

    write_slot(0, "");
    assert_eq!(read_result_opt(scrub_u16()).as_deref(), Some(""));
    write_slot(0, "line\r\n\r\n\r\n  \nend");
    assert_eq!(
        read_result_opt(scrub_u16()).as_deref(),
        Some("line\r\n\r\n\r\n\nend")
    );

    write_slot(0, "Bash");
    write_slot(1, "a\nb");
    let earlier = read_result_opt(duplicate_marker_u16(1)).unwrap();
    assert!(earlier.contains("an earlier Bash result"), "{earlier}");

    write_slot(0, "Bash");
    write_slot(1, "a\nb");
    let previous = read_result_opt(duplicate_marker_u16(0)).unwrap();
    assert!(previous.contains("the previous Bash result"), "{previous}");
}

#[test]
fn compress_and_bound_for_opencode_with_and_without_spill() {
    write_slot(0, "short");
    assert_eq!(compress_u16(0, 100, 5, 5), -1);

    write_slot(0, "short");
    write_slot(1, "spill.txt");
    assert_eq!(compress_u16(1, 100, 5, 5), -1);

    let big = "x".repeat(200);
    write_slot(0, &big);
    let no_spill = read_result_opt(compress_u16(0, 50, 5, 5)).unwrap();
    assert!(no_spill.contains("elided 150 chars"), "{no_spill}");
    assert!(!no_spill.contains("Full output:"), "{no_spill}");

    write_slot(0, &big);
    write_slot(1, "spill.txt");
    let with_spill = read_result_opt(compress_u16(1, 50, 5, 5)).unwrap();
    assert!(
        with_spill.contains("Full output: spill.txt"),
        "{with_spill}"
    );

    write_slot(0, "tiny");
    assert_eq!(bound_for_opencode_u16(0, 0), -1);

    write_slot(0, "tiny");
    write_slot(1, "spill.txt");
    assert_eq!(bound_for_opencode_u16(1, 50), -1);

    let long_oc = "a".repeat(300);
    write_slot(0, &long_oc);
    let oc_no_spill = read_result_opt(bound_for_opencode_u16(0, 120)).unwrap();
    assert!(
        oc_no_spill.contains("rebound compressed output"),
        "{oc_no_spill}"
    );
    assert!(!oc_no_spill.contains("Full output:"), "{oc_no_spill}");

    write_slot(0, &long_oc);
    write_slot(1, "spill.txt");
    let oc_with_spill = read_result_opt(bound_for_opencode_u16(1, 140)).unwrap();
    assert!(
        oc_with_spill.contains("Full output: spill.txt"),
        "{oc_with_spill}"
    );
}

#[test]
fn filter_exports_cover_env_kinds_wrappable_and_command_filtering() {
    write_slot(0, "cmd");
    assert_eq!(env_assign_end_u16(0), 0);
    write_slot(0, "A=1 cmd");
    assert_eq!(env_assign_end_u16(0), 4);
    write_slot(0, "FOO=bar B=2 cmd");
    assert_eq!(env_assign_end_u16(8), 12);

    write_slot(0, "echo ok");
    assert_eq!(kinds_for_u16(), -1);
    write_slot(0, "git status");
    assert_eq!(
        read_result_opt(kinds_for_u16()).as_deref(),
        Some("git-status")
    );
    write_slot(0, "cargo test");
    assert_eq!(
        read_result_opt(kinds_for_u16()).as_deref(),
        Some("test,progress")
    );

    write_slot(0, "cargo test");
    assert_eq!(wrappable_u16(), 1);
    write_slot(0, "echo ok");
    assert_eq!(wrappable_u16(), 0);

    // Empty output -> None.
    write_slot(0, "cargo test");
    write_slot(1, "");
    assert_eq!(filter_command_u16(0), -1);

    // Unfiltered command -> None.
    write_slot(0, "cat a");
    write_slot(1, "hi");
    assert_eq!(filter_command_u16(0), -1);

    // Filtered without `me`.
    write_slot(0, "cargo test");
    write_slot(
        1,
        "test result: ok. 1 passed; 0 failed; finished in 0.01s; finished in 0.02s\n",
    );
    assert_eq!(
        read_result_opt(filter_command_u16(0)).as_deref(),
        Some("test result: ok. 1 passed; finished in 0.01s (0.02s)")
    );

    // Filtered with `me` in slot 2 omits `(owner alice:staff)`.
    write_slot(0, "ls -la");
    write_slot(1, "-rw-r--r-- 1 alice staff 123 Jan 1 12:00 foo.txt\n");
    write_slot(2, "alice");
    assert_eq!(
        read_result_opt(filter_command_u16(1)).as_deref(),
        Some("644 123 foo.txt")
    );

    // Unfiltered command with `me` still returns -1 and releases slot 2.
    write_slot(0, "cat a");
    write_slot(1, "hi");
    write_slot(2, "alice");
    assert_eq!(filter_command_u16(1), -1);
}

// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Integration tests for spill retention budgets and session-end spill clean-up.

use puritanical_tools::hooks::compress::{
    DEFAULT_MAX_CHARS, Limits, OpenCodeInput, SCRUB_MIN, SPILL_MAX_AGE_MS, SPILL_MAX_BYTES,
    SpillBudget, clear_session_spills, compress_for_opencode, prune_spill_with, sha256_hex, spill,
    spill_for_session, transform,
};
use puritanical_tools::hooks::config::Env;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn spill_session_end_removes_exclusive_files_and_keeps_shared() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    clear_session_spills(dir.path(), Some("missing-dir"));
    assert!(!dir.path().join("puritanical-spill").exists());

    let excl = format!("exclusive {}", "a".repeat(3000));
    let shared = format!("shared {}", "b".repeat(3000));
    let other = format!("other {}", "c".repeat(3000));
    let p_excl =
        spill_for_session(&excl, &u16s(&excl), "Bash", dir.path(), Some("sa"), &env).unwrap();
    let p_shared = spill_for_session(
        &shared,
        &u16s(&shared),
        "Bash",
        dir.path(),
        Some("sa"),
        &env,
    )
    .unwrap();
    let _ = spill_for_session(
        &shared,
        &u16s(&shared),
        "Bash",
        dir.path(),
        Some("sb"),
        &env,
    )
    .unwrap();
    let p_other =
        spill_for_session(&other, &u16s(&other), "Bash", dir.path(), Some("sb"), &env).unwrap();

    // Corrupt and invalid session entries are ignored without breaking clean-up.
    let sdir = dir.path().join("puritanical-spill");
    let corrupt_sess = sdir.join(".session-000000000000.json");
    fs::write(&corrupt_sess, r#"{"not":"an-array"}"#).unwrap();
    let invalid_sess = sdir.join(".session-111111111111.json");
    fs::write(
        &invalid_sess,
        r#"["noext","nodash.txt","-0123456789ab.txt","bad/x-0123456789ab.txt","ok-0123456789AB.txt",42]"#,
    )
    .unwrap();

    clear_session_spills(dir.path(), Some("sa"));
    assert!(!p_excl.exists());
    assert!(p_shared.exists());
    assert!(p_other.exists());
    assert!(!corrupt_sess.exists());
    assert!(!invalid_sess.exists());

    // Unknown session and None session-id still prune safely without deleting live files.
    clear_session_spills(dir.path(), Some("unknown-session"));
    clear_session_spills(dir.path(), None);
    assert!(p_shared.exists());
    assert!(p_other.exists());
}

#[test]
fn spill_prune_enforces_byte_cap_and_removes_stale_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    let old_text = format!("old {}", "b".repeat(3000));
    let keep_text = format!("keep {}", "c".repeat(3000));
    let p_old = spill_for_session(
        &old_text,
        &u16s(&old_text),
        "Bash",
        dir.path(),
        Some("s-old"),
        &env,
    )
    .unwrap();
    let p_keep = spill_for_session(
        &keep_text,
        &u16s(&keep_text),
        "Bash",
        dir.path(),
        Some("s-keep"),
        &env,
    )
    .unwrap();

    let sdir = dir.path().join("puritanical-spill");
    let sub_dir = sdir.join("sub-0123456789ab.txt");
    fs::create_dir(&sub_dir).unwrap();
    let keep_name = p_keep.file_name().unwrap().to_str().unwrap();
    let keep_sess = format!(".session-{}.json", &sha256_hex("s-keep")[..12]);
    let old_sess = format!(".session-{}.json", &sha256_hex("s-old")[..12]);

    prune_spill_with(
        &sdir,
        dir.path(),
        Some(keep_name),
        Some(&keep_sess),
        SpillBudget {
            current_ms: now_ms(),
            max_age_ms: SPILL_MAX_AGE_MS,
            max_bytes: 100,
            max_count: 40,
        },
    );
    assert!(p_keep.exists());
    assert!(sdir.join(&keep_sess).exists());
    assert!(!p_old.exists());
    assert!(!sdir.join(&old_sess).exists());
    assert!(sub_dir.is_dir());
}

#[test]
fn spill_prune_enforces_exact_boundaries_and_age_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new();
    let keep_text = format!("keep {}", "d".repeat(3000));
    let p_keep = spill_for_session(
        &keep_text,
        &u16s(&keep_text),
        "Bash",
        dir.path(),
        Some("s-keep"),
        &env,
    )
    .unwrap();
    let sdir = dir.path().join("puritanical-spill");
    let keep_sess = format!(".session-{}.json", &sha256_hex("s-keep")[..12]);
    let t = now_ms();
    let keep_len = fs::metadata(&p_keep).unwrap().len();

    prune_spill_with(
        &sdir,
        dir.path(),
        None,
        None,
        SpillBudget {
            current_ms: t,
            max_age_ms: SPILL_MAX_AGE_MS,
            max_bytes: keep_len,
            max_count: 1,
        },
    );
    assert!(p_keep.exists());
    assert!(sdir.join(&keep_sess).exists());

    prune_spill_with(
        &sdir,
        dir.path(),
        None,
        None,
        SpillBudget {
            current_ms: t + SPILL_MAX_AGE_MS + 60_000,
            max_age_ms: SPILL_MAX_AGE_MS,
            max_bytes: SPILL_MAX_BYTES,
            max_count: 40,
        },
    );
    assert!(!p_keep.exists());
    assert!(!sdir.join(&keep_sess).exists());
}

#[test]
fn spill_sanitises_tool_name_and_guards_empty_or_short_outputs() {
    let env = Env::new();
    let dir_name = tempfile::tempdir().unwrap();
    let keep_text = format!("keep {}", "d".repeat(3000));
    let custom = spill(
        &keep_text,
        &u16s(&keep_text),
        "my-tool_1",
        dir_name.path(),
        &env,
    )
    .unwrap();
    assert!(
        custom
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("my-tool_1-")
    );

    let dir_empty = tempfile::tempdir().unwrap();
    let long_text = format!("line\n{}", "x".repeat(DEFAULT_MAX_CHARS + 500));
    let _ = transform(
        &long_text,
        Limits::default(),
        Some(""),
        Some(dir_empty.path()),
        None,
        &env,
    );
    assert!(!dir_empty.path().join("puritanical-spill").exists());

    let dir_oc = tempfile::tempdir().unwrap();
    let mid_text = "a".repeat(SCRUB_MIN + 200);
    let _ = compress_for_opencode(
        &OpenCodeInput {
            tool_name: "Bash",
            text: &mid_text,
            mode: "on",
            session_id: Some("s-oc"),
            call_id: None,
            command: None,
            state_dir_override: Some(dir_oc.path()),
        },
        &env,
    );
    assert!(!dir_oc.path().join("puritanical-spill").exists());
}

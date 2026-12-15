// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Tests for `puritanical_tools::hooks::config` (`fs_safe`, `win_launch`, config resolution).

#[cfg(windows)]
use puritanical_tools::hooks::config::find_on_path;
use puritanical_tools::hooks::config::{
    Env, LaunchPlan, MAX_CONFIG_BYTES, SafeRead, Sections, active_output_style, alias_old_env,
    claude_dir, config_dir, copilot_dir, default_mode, env_get, env_non_empty, explicit_sections,
    filter_sections, find_program, home_dir, home_dir_with, is_link, is_old_statusline,
    is_owned_statusline, launch_plan, legacy_setting, migrate_old_config, migrate_old_state,
    move_if_absent, old_config_dir, opencode_dir, opencode_state_dir, parse_json_loose, quote_win,
    raw_process_env, read_flag, read_json_file, read_regular_file, read_settings_text,
    replaceable_file, resolve_sections, safe_atomic_write, safe_read_text, safe_write_flag,
    sections, secure_directory, shell_arg,
};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

fn make_env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

#[test]
fn env_aliasing_and_home_resolution() {
    let env = alias_old_env(make_env(&[
        ("CHISLE_DEFAULT_MODE", "off"),
        ("CHISLE_COMPRESS", "0"),
        ("PURITANICAL_COMPRESS", ""),
        ("OTHER", "1"),
    ]));
    assert_eq!(env_get(&env, "PURITANICAL_DEFAULT_MODE"), Some("off"));
    assert_eq!(env_get(&env, "PURITANICAL_COMPRESS"), Some(""));
    assert_eq!(env_non_empty(&env, "PURITANICAL_COMPRESS"), None);
    assert_eq!(env_non_empty(&env, "PURITANICAL_DEFAULT_MODE"), Some("off"));
    assert!(!raw_process_env().is_empty());

    let empty = Env::new();
    assert_eq!(home_dir_with(&empty, || None), None);
    assert_eq!(
        home_dir_with(&empty, || Some(PathBuf::from("/os-home"))),
        Some(PathBuf::from("/os-home"))
    );
    assert!(home_dir(&empty).is_some());
    assert!(home_dir(&make_env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\u")])).is_some());
    assert!(
        home_dir(&make_env(&[("HOME", "/u/only")]))
            .unwrap()
            .ends_with("only")
    );
}

#[cfg(windows)]
#[test]
fn windows_env_lookup_is_case_insensitive() {
    let env = alias_old_env(make_env(&[
        ("chisle_default_mode", "off"),
        ("chisle_compress", "0"),
        ("Puritanical_Compress", ""),
        ("éééé", "1"),
        ("ABCDEFé_VAR", "1"),
    ]));
    assert_eq!(env_get(&env, "PURITANICAL_DEFAULT_MODE"), Some("off"));
    assert_eq!(env_get(&env, "PURITANICAL_COMPRESS"), Some(""));
    assert_eq!(env_non_empty(&env, "PURITANICAL_COMPRESS"), None);
}

#[test]
fn config_and_harness_directories() {
    let empty = Env::new();
    let e_home = make_env(&[("HOME", "/u/home"), ("USERPROFILE", "C:\\u\\home")]);
    assert_eq!(
        claude_dir(&make_env(&[("CLAUDE_CONFIG_DIR", "/c")])),
        Some(PathBuf::from("/c"))
    );
    assert!(claude_dir(&e_home).unwrap().ends_with(".claude"));
    assert_eq!(
        copilot_dir(&make_env(&[("COPILOT_HOME", "/cp")])),
        Some(PathBuf::from("/cp"))
    );
    assert!(copilot_dir(&e_home).unwrap().ends_with(".copilot"));
    assert_eq!(
        opencode_dir(&make_env(&[("OPENCODE_CONFIG_DIR", "/oc")]), None),
        Some(PathBuf::from("/oc"))
    );
    assert_eq!(
        opencode_dir(&make_env(&[("XDG_CONFIG_HOME", "/xdg")]), None),
        Some(PathBuf::from("/xdg/opencode"))
    );
    assert_eq!(
        opencode_dir(&empty, Some(Path::new("/h"))),
        Some(PathBuf::from("/h/.config/opencode"))
    );
    assert!(opencode_dir(&e_home, None).unwrap().ends_with("opencode"));
    assert_eq!(
        opencode_state_dir(&make_env(&[("PURITANICAL_STATE_DIR", "/st")]), None),
        Some(PathBuf::from("/st"))
    );
    assert_eq!(
        opencode_state_dir(&empty, Some(Path::new("/h"))),
        Some(PathBuf::from("/h/.config/opencode"))
    );
    assert_eq!(
        config_dir(&make_env(&[("XDG_CONFIG_HOME", "/xdg")])),
        Some(PathBuf::from("/xdg/puritanical"))
    );
    assert_eq!(
        old_config_dir(&make_env(&[("XDG_CONFIG_HOME", "/xdg")])),
        Some(PathBuf::from("/xdg/chisle"))
    );
    assert!(config_dir(&e_home).unwrap().ends_with("puritanical"));
}

#[test]
fn migration_statusline_and_loose_json() {
    let dir = tempfile::tempdir().unwrap();
    let xdg = dir.path().join("xdg");
    let old = xdg.join("chisle");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("config.json"), r#"{"defaultMode":"off"}"#).unwrap();
    fs::write(old.join(".chisle-active"), "on").unwrap();
    let env = make_env(&[("XDG_CONFIG_HOME", xdg.to_str().unwrap())]);
    assert_eq!(migrate_old_config(&env), 2);
    assert_eq!(migrate_old_config(&env), 0);
    assert!(xdg.join("puritanical").join("config.json").is_file());
    assert!(!old.exists());
    assert_eq!(migrate_old_state(dir.path(), dir.path()), 0);
    assert!(!move_if_absent(
        &dir.path().join("nope"),
        &dir.path().join("dst")
    ));
    let blocker = dir.path().join("blocker");
    fs::write(&blocker, "x").unwrap();
    fs::write(dir.path().join("src"), "y").unwrap();
    assert!(!move_if_absent(&dir.path().join("src"), &blocker));
    assert!(!move_if_absent(
        &dir.path().join("src"),
        &blocker.join("sub")
    ));
}

#[test]
fn statusline_and_json_comments() {
    assert!(!is_old_statusline(&json!("str")));
    assert!(!is_old_statusline(&json!({"type": "command"})));
    assert!(!is_old_statusline(
        &json!({"type": "command", "command": 1})
    ));
    assert!(!is_old_statusline(
        &json!({"type": "command", "command": "echo hi"})
    ));
    assert!(!is_owned_statusline(
        &json!({"type": "command", "command": "echo hi"})
    ));

    let commented = "\u{FEFF}{\n// line\n\"a\": \"http://x/*y*/\\\"z\", /* block */ \"b\": 2\n}";
    assert_eq!(parse_json_loose(commented).unwrap()["b"], 2);
    assert_eq!(parse_json_loose("{\"ok\":true}").unwrap()["ok"], true);
    assert_eq!(parse_json_loose("{bad"), None);
    assert_eq!(parse_json_loose("{\"a\":1} /*"), None);
    assert_eq!(parse_json_loose("{\"a\":\"unclosed"), None);
}

#[test]
fn default_mode_and_legacy_settings() {
    let dir = tempfile::tempdir().unwrap();
    let xdg = dir.path().join("xdg");
    let cfg_dir = xdg.join("puritanical");
    fs::create_dir_all(&cfg_dir).unwrap();
    let bom_flag = dir.path().join(".puritanical-bom");
    fs::write(&bom_flag, "\u{FEFF}on\n").unwrap();
    assert_eq!(read_flag(&bom_flag), Some("on"));
    let env = make_env(&[("XDG_CONFIG_HOME", xdg.to_str().unwrap())]);
    assert_eq!(default_mode(&env), "on");
    assert_eq!(legacy_setting(&env), None);

    let lenv = make_env(&[("PURITANICAL_DEFAULT_MODE", "ULTRA")]);
    assert_eq!(
        legacy_setting(&lenv),
        Some(("ultra".into(), "PURITANICAL_DEFAULT_MODE".into()))
    );
    let non_legacy = make_env(&[
        ("PURITANICAL_DEFAULT_MODE", "on"),
        ("XDG_CONFIG_HOME", xdg.to_str().unwrap()),
    ]);
    assert_eq!(legacy_setting(&non_legacy), None);
    assert_eq!(
        default_mode(&make_env(&[("PURITANICAL_DEFAULT_MODE", "OFF")])),
        "off"
    );

    fs::write(
        cfg_dir.join("config.json"),
        r#"{"defaultMode":"lite","sections":{"prose":false,"code":true}}"#,
    )
    .unwrap();
    assert!(legacy_setting(&env).is_some_and(|(m, _)| m == "lite"));
    assert_eq!(
        sections(&env),
        Sections {
            prose: false,
            code: true
        }
    );
    assert_eq!(explicit_sections(&env), (Some(false), Some(true)));

    fs::write(cfg_dir.join("config.json"), r#"{"defaultMode":"off"}"#).unwrap();
    assert_eq!(default_mode(&env), "off");
    assert_eq!(sections(&env), Sections::default());
    assert_eq!(explicit_sections(&env), (None, None));
    assert_eq!(legacy_setting(&env), None);

    fs::write(cfg_dir.join("config.json"), r#"{"defaultMode":["off"]}"#).unwrap();
    assert_eq!(default_mode(&env), "off");
    fs::write(cfg_dir.join("config.json"), r#"{"defaultMode":["lite"]}"#).unwrap();
    assert!(legacy_setting(&env).is_some_and(|(m, _)| m == "lite"));
}

#[test]
fn sections_filtering_cases() {
    let md = "# Title\n\n## Prose: Laconic\nprose\n\n## Code Rules\ncode\n";
    let no_prose = Sections {
        prose: false,
        code: true,
    };
    assert_eq!(filter_sections("", no_prose, None, None), "");
    assert_eq!(filter_sections(md, Sections::default(), None, None), md);
    let filtered = filter_sections(
        md,
        no_prose,
        Some(&["Prose: Laconic"]),
        Some(&["Code Rules"]),
    );
    assert!(!filtered.contains("prose") && filtered.contains("code"));
}

#[test]
fn output_style_precedence_cases() {
    let dir = tempfile::tempdir().unwrap();
    let (claude, proj) = (dir.path().join("claude"), dir.path().join("proj"));
    fs::create_dir_all(proj.join(".claude")).unwrap();
    fs::create_dir_all(&claude).unwrap();
    let style = || active_output_style(&proj, &claude);
    assert_eq!(style(), None);

    fs::write(
        claude.join("settings.json"),
        "// u\n{\"outputStyle\":\"Explanatory\"}",
    )
    .unwrap();
    assert_eq!(style().as_deref(), Some("Explanatory"));
    fs::write(
        proj.join(".claude").join("settings.json"),
        r#"{"outputStyle":123}"#,
    )
    .unwrap();
    assert_eq!(style().as_deref(), Some("Explanatory"));
    fs::write(
        proj.join(".claude").join("settings.json"),
        r#"{"outputStyle":"  "}"#,
    )
    .unwrap();
    assert_eq!(style().as_deref(), Some("Explanatory"));
    fs::write(
        proj.join(".claude").join("settings.local.json"),
        r#"{"outputStyle":"Default"}"#,
    )
    .unwrap();
    assert_eq!(style(), None);
}

#[test]
fn resolve_sections_output_style_and_override_cases() {
    let dir = tempfile::tempdir().unwrap();
    let (xdg, claude, proj) = (
        dir.path().join("xdg"),
        dir.path().join("claude"),
        dir.path().join("proj"),
    );
    fs::create_dir_all(proj.join(".claude")).unwrap();
    fs::create_dir_all(&claude).unwrap();
    let env = make_env(&[("XDG_CONFIG_HOME", xdg.to_str().unwrap())]);
    assert!(resolve_sections(&env, &proj, &claude).prose);

    fs::write(
        claude.join("settings.json"),
        "// u\n{\"outputStyle\":\"Explanatory\"}",
    )
    .unwrap();
    let r = resolve_sections(&env, &proj, &claude);
    assert!(!r.prose && r.output_style.as_deref() == Some("Explanatory"));

    fs::create_dir_all(xdg.join("puritanical")).unwrap();
    fs::write(
        xdg.join("puritanical").join("config.json"),
        r#"{"sections":{"prose":true}}"#,
    )
    .unwrap();
    fs::write(
        proj.join(".claude").join("settings.local.json"),
        r#"{"outputStyle":"Custom"}"#,
    )
    .unwrap();
    let explicit = resolve_sections(&env, &proj, &claude);
    assert!(explicit.prose && explicit.output_style.is_none());
}

#[test]
fn fs_safe_reads_writes_flags_and_adversarial_cases() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    assert!(!is_link(&missing) && replaceable_file(&missing));
    assert_eq!(safe_read_text(&missing, 64), SafeRead::Missing);
    assert_eq!(read_json_file(&missing, MAX_CONFIG_BYTES), None);

    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    assert!(!replaceable_file(&sub));
    assert_eq!(safe_read_text(&sub, 64), SafeRead::Unsafe);

    let f = sub.join("flag");
    safe_write_flag(&f, "ON\n", dir.path(), false);
    assert!(!is_link(&f));
    assert_eq!(read_flag(&f), Some("on"));
    assert_eq!(safe_read_text(&f, 1), SafeRead::Unsafe);
    assert!(read_settings_text(&f).unwrap().is_some());
    assert!(read_regular_file(&f, 64).unwrap().is_some());
    assert!(safe_atomic_write(
        &sub.join("state.json"),
        "{}",
        Some(dir.path())
    ));
    assert!(!safe_atomic_write(&sub, "{}", Some(dir.path())));
    assert!(!secure_directory(&f.join("under-file"), Some(dir.path())));

    assert!(secure_directory(&sub, None) && secure_directory(&sub, Some(dir.path())));
    assert!(!secure_directory(
        &sub,
        Some(&dir.path().join("nonexistent-root"))
    ));
    let nested_flag = dir.path().join("new-dir").join("flag");
    safe_write_flag(&nested_flag, "on", dir.path(), false);
    assert_eq!(read_flag(&nested_flag), Some("on"));
    assert_eq!(
        puritanical_tools::hooks::config::flag_write_directory(&f.join("flag"), dir.path(), false),
        None
    );
    safe_write_flag(Path::new("/"), "on", dir.path(), false);
    safe_write_flag(&f.join("sub").join("flag"), "on", dir.path(), false);
    fs::write(&f, "bogus").unwrap();
    assert_eq!(read_flag(&f), None);
}

#[cfg(unix)]
#[test]
fn fs_safe_unix_symlinks_and_uid_checks() {
    use puritanical_tools::hooks::config::flag_write_directory;
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.txt");
    fs::write(&real, "on").unwrap();
    let link = dir.path().join("link.txt");
    symlink(&real, &link).unwrap();
    assert!(is_link(&link) && !replaceable_file(&link));
    assert_eq!(safe_read_text(&link, 64), SafeRead::Unsafe);
    assert_eq!(read_flag(&link), None);
    safe_write_flag(&link, "off", dir.path(), false);
    assert_eq!(fs::read_to_string(&real).unwrap(), "on");

    let target_dir = dir.path().join("target");
    fs::create_dir(&target_dir).unwrap();
    let link_dir = dir.path().join("linked-dir");
    symlink(&target_dir, &link_dir).unwrap();
    assert!(!secure_directory(&link_dir, Some(dir.path())));
    assert!(flag_write_directory(&link_dir.join("f"), dir.path(), false).is_some());

    let link_to_file = dir.path().join("link-file-dir");
    symlink(&real, &link_to_file).unwrap();
    assert_eq!(
        flag_write_directory(&link_to_file.join("f"), dir.path(), true),
        None
    );
    safe_write_flag(&link_to_file.join("f"), "on", dir.path(), false);
    let root_link = dir.path().join("root-dir");
    symlink(Path::new("/"), &root_link).unwrap();
    let _ = flag_write_directory(&root_link.join("f"), dir.path(), true);
}

#[test]
fn rooted_state_writes_leave_outside_directories_absent() {
    let root = tempfile::tempdir().unwrap();
    let unrelated = tempfile::tempdir().unwrap();
    let outside = unrelated.path().join("missing");

    assert!(!secure_directory(&outside, Some(root.path())));
    assert!(!safe_atomic_write(
        &outside.join("state"),
        "x",
        Some(root.path())
    ));
    assert!(!outside.exists());
}

#[cfg(unix)]
#[test]
fn safe_write_flag_leaves_a_searchable_but_unreadable_directory_alone() {
    use puritanical_tools::hooks::config::flag_write_directory;
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::geteuid().is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("flags");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o300)).unwrap();
    let flag = dir.join("active");

    let secure = secure_directory(&dir, Some(root.path()));
    let validated = flag_write_directory(&flag, root.path(), false);
    safe_write_flag(&flag, "on", root.path(), false);

    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(secure);
    assert_eq!(validated.as_deref(), Some(dir.as_path()));
    assert!(fs::read_dir(&dir).unwrap().next().is_none());
}

#[test]
fn win_launch_quoting_and_path_lookup() {
    assert_eq!(quote_win("plain"), "plain");
    assert_eq!(quote_win(""), "\"\"");
    assert_eq!(quote_win("a b"), "\"a b\"");
    assert_eq!(quote_win("a\\\"b\\"), "\"a\\\\\\\"b\\\\\"");
    assert!(shell_arg("%PATH%&echo").contains("%%cd:~,%"));

    assert_eq!(
        find_program("tool", "\"C:\\bin\";\\", ".EXE;.CMD", |p| p
            == "C:\\bin\\tool.EXE")
        .as_deref(),
        Some("C:\\bin\\tool.EXE")
    );
    assert_eq!(
        find_program("tool.exe", "C:\\bin", ".EXE", |p| p == "C:\\bin\\tool.exe").as_deref(),
        Some("C:\\bin\\tool.exe")
    );
    assert_eq!(
        find_program("dir/tool", "C:\\bin", ".EXE", |p| p == "dir/tool.EXE").as_deref(),
        Some("dir/tool.EXE")
    );
    assert_eq!(
        find_program("x", "\\", ".EXE", |p| p == "\\x.EXE").as_deref(),
        Some("\\x.EXE")
    );
    assert_eq!(find_program("missing", "C:\\bin", ".EXE", |_| false), None);
}

#[cfg(windows)]
#[test]
fn win_find_on_path_live_fs() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("demo.EXE"), "x").unwrap();
    let d = dir.path().to_str().unwrap();
    assert!(find_on_path("demo", d, "").is_some() && find_on_path("demo", d, ".EXE").is_some());
}

#[test]
fn win_launch_plans() {
    let args = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    assert_eq!(
        launch_plan(&[], true, |_| None),
        LaunchPlan::Error("missing command")
    );
    assert_eq!(
        launch_plan(&args(&["echo", "hi"]), false, |_| None),
        LaunchPlan::Exec {
            file: "echo".into(),
            args: args(&["hi"]),
            shell: false
        }
    );
    assert_eq!(
        launch_plan(&args(&["nope"]), true, |_| None),
        LaunchPlan::Error("not found on PATH")
    );
    assert_eq!(
        launch_plan(&args(&["./local"]), true, |_| None),
        LaunchPlan::Exec {
            file: "./local".into(),
            args: vec![],
            shell: false
        }
    );
    assert_eq!(
        launch_plan(&args(&["app", "1"]), true, |_| Some("C:\\app.exe".into())),
        LaunchPlan::Exec {
            file: "C:\\app.exe".into(),
            args: args(&["1"]),
            shell: false
        }
    );
    assert_eq!(
        launch_plan(&args(&["shim", "a\nb"]), true, |_| Some(
            "C:\\shim.cmd".into()
        )),
        LaunchPlan::Error("a .cmd or .bat shim cannot take an argument with a line break")
    );
    assert!(matches!(
        launch_plan(&args(&["shim", "a&b"]), true, |_| Some(
            "C:\\shim.bat".into()
        )),
        LaunchPlan::Exec { shell: true, .. }
    ));
}

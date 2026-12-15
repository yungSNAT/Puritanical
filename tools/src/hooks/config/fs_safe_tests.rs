// SPDX-License-Identifier: Apache-2.0 AND MIT

use super::*;

#[test]
fn read_limited_rejects_oversized_and_absolute_clean_normalizes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.txt");
    fs::write(&file, "0123456789").unwrap();
    let f = File::open(&file).unwrap();
    assert_eq!(read_limited_text(f, 5).unwrap(), None);
    let f2 = File::open(&file).unwrap();
    assert_eq!(
        read_limited_text(f2, 10).unwrap().as_deref(),
        Some("0123456789")
    );

    let cleaned = absolute_clean(Path::new("./a/b/../c"));
    assert!(cleaned.is_absolute());
    assert!(cleaned.ends_with(Path::new("a").join("c")));
}

#[test]
fn remove_files_in_secure_dir_rejects_traversal_and_absolute_names() {
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let victim = root.path().join("victim.txt");
    let keep = sub.join("keep.txt");
    fs::write(&victim, "stay").unwrap();
    fs::write(&keep, "stay").unwrap();

    let bad = vec![
        "../victim.txt".to_string(),
        "..\\victim.txt".to_string(),
        victim.to_string_lossy().into_owned(),
        ".".to_string(),
        "..".to_string(),
        String::new(),
    ];
    remove_files_in_secure_dir(&sub, root.path(), &bad);
    assert!(victim.is_file());
    assert!(keep.is_file());

    remove_files_in_secure_dir(&sub, root.path(), &["keep.txt".to_string()]);
    assert!(!keep.exists());
}

#[cfg(unix)]
#[test]
fn open_and_verify_rejects_mismatched_inode_and_dir_recheck_cleans_temp() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    fs::write(&a, "one").unwrap();
    fs::write(&b, "two").unwrap();
    let meta_a = fs::symlink_metadata(&a).unwrap();
    assert_eq!(open_and_verify_regular(&b, &meta_a, 64).unwrap(), None);

    let link = dir.path().join("dest.link");
    symlink(&a, &link).unwrap();
    let dir_fd = open_secure_dir_fd(dir.path(), Some(dir.path())).unwrap();
    assert!(write_private_in_dir(&dir_fd, "tmp.file", "dest.link", b"hi").is_err());
    assert!(!dir.path().join("tmp.file").exists());
    assert!(!safe_atomic_write(Path::new("/"), "x", Some(dir.path())));
}

#[cfg(unix)]
#[test]
fn rooted_writes_create_nested_directories_without_traversing_links() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let link = root.path().join("linked");
    symlink(other.path(), &link).unwrap();

    assert!(!safe_atomic_write(
        &link.join("child/data"),
        "x",
        Some(root.path())
    ));
    assert!(!secure_directory(&link.join("child"), Some(root.path())));
    assert!(!secure_directory(
        &other.path().join("outside"),
        Some(root.path())
    ));
    assert!(fs::read_dir(other.path()).unwrap().next().is_none());

    let victim = other.path().join("keep.txt");
    fs::write(&victim, "stay").unwrap();
    remove_files_in_secure_dir(&link, root.path(), &["keep.txt".to_string()]);
    assert!(victim.is_file());
    fs::remove_file(&victim).unwrap();

    let fresh = other.path().join("new-root");
    assert!(secure_directory(&fresh, Some(&fresh)));
    assert!(fresh.is_dir());

    let root_link = other.path().join("root-link");
    symlink(root.path(), &root_link).unwrap();
    let allowed = root_link.join("nested/child/data");
    assert!(safe_atomic_write(&allowed, "x", Some(&root_link)));
    assert_eq!(fs::read_to_string(allowed).unwrap(), "x");
}

#[cfg(windows)]
#[test]
fn write_temp_recheck_cleans_up_when_dest_is_dir() {
    let dir = tempfile::tempdir().unwrap();
    let subdir = dir.path().join("dest-dir");
    fs::create_dir(&subdir).unwrap();
    let tmp = dir.path().join("tmp.file");
    assert!(write_private_temp_and_rename(&tmp, &subdir, b"hi").is_err());
    assert!(!tmp.exists());
}

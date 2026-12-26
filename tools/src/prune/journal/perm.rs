// SPDX-License-Identifier: Apache-2.0

//! Private journal permissions and saved Unix file-mode restoration.

use super::super::io;
#[cfg(windows)]
use super::link;
#[cfg(not(windows))]
use super::rename;
use super::{fill, step, sync_dir, temp};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::path::Path;

/// Creates a journal directory readable and writable only by the owner on Unix.
pub(super) fn create_private_dir(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(io(dir))
    }
    #[cfg(not(unix))]
    fs::create_dir(dir).map_err(io(dir))
}

/// Creates a brand-new file exclusively, using mode `0600` on Unix when `private`.
pub(super) fn open_new(path: &Path, private: bool) -> std::io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let _ = private;
    opts.open(path)
}

/// Applies either an explicit saved Unix mode or the existing destination file's
/// permissions to `tmp` before renaming it into place.
pub(super) fn apply_mode(
    tmp: &Path,
    meta: Option<&fs::Metadata>,
    mode: Option<u32>,
) -> Result<(), String> {
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        return fs::set_permissions(tmp, fs::Permissions::from_mode(m)).map_err(io(tmp));
    }
    let _ = mode;
    if let Some(m) = meta.filter(|m| m.is_file()) {
        fs::set_permissions(tmp, m.permissions()).map_err(io(tmp))?;
    }
    Ok(())
}

/// Writes through an exclusive sibling and preserves regular file permissions
/// (or applies an explicit Unix `mode` when restoring a private/ignored file).
pub(super) fn replace_with_mode(
    path: &Path,
    bytes: &[u8],
    mode: Option<u32>,
) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).ok();
    step()?;
    let new = |t: &Path| open_new(t, mode.is_some());
    let (tmp, mut f) = temp::fresh(path, new)?;
    let filled = fill(&mut f, &tmp, bytes);
    drop(f);
    let moved = filled.and_then(|()| swap(&tmp, path, meta.as_ref(), mode));
    if moved.is_err() {
        #[cfg(windows)]
        link::cleanup_tmp(&tmp, path, meta.is_some());
        #[cfg(not(windows))]
        let _ = fs::remove_file(&tmp);
    }
    moved?;
    sync_dir(path.parent().unwrap_or(Path::new(".")))
}

fn swap(
    tmp: &Path,
    path: &Path,
    meta: Option<&fs::Metadata>,
    mode: Option<u32>,
) -> Result<(), String> {
    apply_mode(tmp, meta, mode)?;
    #[cfg(windows)]
    {
        let _ = meta;
        link::rename_over_link(tmp, path)
    }
    #[cfg(not(windows))]
    rename(tmp, path)
}

/// Serialises non-empty saved Unix file modes into `journal.json`.
pub(super) fn write_orig_modes(obj: &mut Value, modes: &BTreeMap<usize, u32>) {
    if !modes.is_empty() {
        let pairs: Vec<[u64; 2]> = modes
            .iter()
            .map(|(&n, &m)| [n as u64, u64::from(m)])
            .collect();
        obj["orig_modes"] = json!(pairs);
    }
}

/// Reads saved Unix file modes from `journal.json`.
pub(super) fn read_orig_modes(v: &Value) -> BTreeMap<usize, u32> {
    let mut out = BTreeMap::new();
    let Some(arr) = v["orig_modes"].as_array() else {
        return out;
    };
    for pair in arr {
        if let Some(items) = pair.as_array()
            && items.len() == 2
            && let (Some(n), Some(m)) = (items[0].as_u64(), items[1].as_u64())
        {
            out.insert(n as usize, m as u32);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orig_modes_round_trip_and_omit_when_empty() {
        let mut empty = json!({});
        write_orig_modes(&mut empty, &BTreeMap::new());
        assert!(empty.get("orig_modes").is_none());
        assert!(read_orig_modes(&empty).is_empty());

        let modes = BTreeMap::from([(0usize, 0o600u32), (2usize, 0o640u32)]);
        let mut obj = json!({});
        write_orig_modes(&mut obj, &modes);
        assert_eq!(read_orig_modes(&obj), modes);
        assert!(read_orig_modes(&json!({"orig_modes": [[1], [1, 2, 3]]})).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_and_file_modes_are_restricted_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let d = tempfile::tempdir().expect("tempdir");
        let sub = d.path().join("priv");
        create_private_dir(&sub).expect("dir");
        assert_eq!(
            fs::symlink_metadata(&sub)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let priv_f = sub.join("secret");
        open_new(&priv_f, true).expect("private");
        assert_eq!(
            fs::symlink_metadata(&priv_f)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let pub_f = sub.join("plain");
        open_new(&pub_f, false).expect("plain");
        assert_ne!(
            fs::symlink_metadata(&pub_f)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        apply_mode(&pub_f, None, Some(0o640)).expect("apply_mode");
        assert_eq!(
            fs::symlink_metadata(&pub_f)
                .expect("meta")
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }
}

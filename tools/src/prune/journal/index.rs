// SPDX-License-Identifier: Apache-2.0

//! Read the undo index without discarding copies if its path list is missing.

use super::{Entries, io, perm, plain_file};
use serde_json::Value;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// The entries of the journal in `dir`. A folder with no `journal.json` and
/// no original copied yet (a crash as the run began) lists nothing.
pub(super) fn listed(dir: &Path) -> Result<Entries, String> {
    let path = dir.join("journal.json");
    plain_file(&path)?;
    let empty = |name: &str| match fs::read_dir(dir.join(name)) {
        Ok(mut entries) => entries.next().is_none(),
        Err(e) => e.kind() == ErrorKind::NotFound,
    };
    let text = match fs::read_to_string(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if empty("orig") && empty("wrote") {
                return Ok(Entries::default());
            }
            return Err(format!(
                "{} is missing. No files changed. Check orig and wrote for recovery copies.",
                path.display()
            ));
        }
        r => r.map_err(io(&path))?,
    };
    let bad = || format!("{}: not a prune journal", path.display());
    let v: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    let files = v["files"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|f| f.as_str().map(str::to_string).ok_or_else(bad))
        .collect::<Result<_, _>>()?;
    let nums = |k: &str| -> Vec<usize> {
        let all = v[k].as_array().map_or(&[][..], Vec::as_slice);
        all.iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .collect()
    };
    Ok(Entries {
        files,
        created: nums("created"),
        deleted: nums("deleted"),
        orig_links: nums("orig_links"),
        now_links: nums("now_links"),
        #[cfg(windows)]
        orig_dir_links: nums("orig_dir_links"),
        #[cfg(windows)]
        orig_file_links: nums("orig_file_links"),
        orig_modes: perm::read_orig_modes(&v),
        complete: v["complete"] == true,
    })
}

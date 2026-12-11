//! Crash-safe file writes for user documents (plan/v2 M0, "zero data loss").
//!
//! `fs::write` truncates the target first, so a crash or power loss mid-write
//! leaves a half-written or empty file. Here the bytes go to a temp file in
//! the same directory, are fsynced, and the temp file is renamed over the
//! target. A rename within one filesystem is atomic, so readers see either
//! the old file or the new one, never a mix. The directory is fsynced too,
//! so the rename itself survives a power cut.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Atomically replace `path` with `bytes`. Creates the file if missing.
/// On error the original file is untouched and the temp file is removed.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    // Same directory so the rename never crosses filesystems; pid + nanos so
    // two concurrent saves of the same file can't share a temp name.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".{}.{}.{}.tmp", name.to_string_lossy(), std::process::id(), nanos));

    let result = (|| {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        // Keep the original file's permissions when replacing it.
        if let Ok(meta) = fs::metadata(path) {
            fs::set_permissions(&tmp, meta.permissions())?;
        }
        fs::rename(&tmp, path)?;
        // fsync the directory so the rename is durable (no-op where unsupported).
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kite-atomic-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_and_replaces_without_leftover_temp_files() {
        let dir = scratch("replace");
        let file = dir.join("a.kite-diagram");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two, longer").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two, longer");
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "temp files left behind: {names:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_write_keeps_the_original() {
        let dir = scratch("fail");
        let file = dir.join("keep.kite-diagram");
        write_atomic(&file, b"original").unwrap();
        // Target is a directory now: the rename must fail, original content stays elsewhere.
        let bad = dir.join("sub");
        fs::create_dir_all(bad.join("child")).unwrap();
        assert!(write_atomic(&bad, b"new").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"original");
        let leftovers = fs::read_dir(&dir).unwrap().filter(|e| {
            e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")
        }).count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(dir).unwrap();
    }
}

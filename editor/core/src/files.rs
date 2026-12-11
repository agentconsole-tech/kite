//! Reading and writing files under a resolved root.
//!
//! Reads are streamed: the hash is always of the full file, but text is only
//! kept up to [`MAX_EDITABLE_BYTES`]. Binary files (a NUL byte) and files over
//! the cap open read-only with a notice.
//!
//! Saves are atomic (temp file in the same folder → rename) and guarded by the
//! SHA-256 the window read. A file that changed on disk, or appeared where the
//! window expected a new file, is a conflict — never a silent overwrite.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use org_core::{OrgError, Result};
use sha2::{Digest, Sha256};

use crate::model::{EditorFile, EditorSaved};

/// Files larger than this open read-only.
pub const MAX_EDITABLE_BYTES: u64 = 10 * 1024 * 1024;
/// Files above this stay editable but open with language features off.
pub const LARGE_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Files with more lines than this also open with language features off.
pub const LARGE_FILE_LINES: usize = 50_000;
const CHUNK: usize = 64 * 1024;

/// SHA-256, lowercase hex.
pub fn hash_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

struct Scan {
    hash: String,
    size: u64,
    binary: bool,
    /// Only the first `MAX_EDITABLE_BYTES` plus at most one chunk.
    bytes: Vec<u8>,
}

fn scan(path: &Path) -> Result<Scan> {
    let mut file = fs::File::open(path).map_err(|e| OrgError::storage(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut bytes = Vec::new();
    let mut buf = vec![0u8; CHUNK];
    let mut binary = false;
    let mut size = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| OrgError::storage(e.to_string()))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buf[..n]);
        if buf[..n].contains(&0) {
            binary = true;
        }
        if size <= MAX_EDITABLE_BYTES {
            bytes.extend_from_slice(&buf[..n]);
        }
    }
    Ok(Scan {
        hash: hex::encode(hasher.finalize()),
        size,
        binary,
        bytes,
    })
}

/// Read one file. `rel` is only used for the payload and messages.
pub fn read(path: &Path, rel: &str) -> Result<EditorFile> {
    let meta = fs::metadata(path).map_err(|_| OrgError::not_found(format!("`{rel}`")))?;
    if !meta.is_file() {
        return Err(OrgError::invalid(format!("`{rel}` is a folder")));
    }
    let scan = scan(path)?;
    let truncated = scan.size > MAX_EDITABLE_BYTES;
    let bom = !scan.binary && !truncated && scan.bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let body = if bom {
        &scan.bytes[3..]
    } else {
        &scan.bytes[..]
    };
    let line_ending = if !scan.binary && !truncated && body.windows(2).any(|pair| pair == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let (text, bad_utf8) = if scan.binary || truncated {
        (None, false)
    } else {
        match std::str::from_utf8(body) {
            // The editor works in LF; the original ending is restored on save.
            Ok(t) => (Some(t.replace("\r\n", "\n")), false),
            Err(_) => (None, true),
        }
    };
    let read_only = scan.binary || truncated || bad_utf8;
    let many_lines = text
        .as_ref()
        .is_some_and(|t| t.lines().count() > LARGE_FILE_LINES);
    let large = !scan.binary && !truncated && (scan.size > LARGE_FILE_BYTES || many_lines);
    let notice = if scan.binary {
        Some("Binary file; opening read-only.".to_string())
    } else if truncated {
        Some(format!(
            "Larger than {} MB; opening read-only.",
            MAX_EDITABLE_BYTES / (1024 * 1024)
        ))
    } else if bad_utf8 {
        Some("Not UTF-8; opening read-only.".to_string())
    } else if large {
        Some("Large file: language features are off.".to_string())
    } else {
        None
    };
    Ok(EditorFile {
        path: rel.to_string(),
        size: scan.size,
        mtime_ms: mtime_ms(&meta),
        hash: scan.hash,
        text,
        binary: scan.binary,
        line_ending: line_ending.to_string(),
        bom,
        large,
        truncated,
        read_only,
        notice,
    })
}

/// Write `text` to `path`, refusing when the file no longer matches
/// `base_hash`. `None` means "this file is new": an existing file is a conflict.
/// `force` skips the guard (the UI asks before using it).
pub fn write(
    path: &Path,
    text: &str,
    base_hash: Option<&str>,
    line_ending: &str,
    bom: bool,
    force: bool,
) -> Result<EditorSaved> {
    if !force {
        match base_hash {
            Some(expected) => {
                if !path.is_file() {
                    return Err(OrgError::conflict(
                        "This file was deleted or renamed on disk; reload it before saving",
                        None,
                    ));
                }
                let current = scan(path)?.hash;
                if current != expected {
                    return Err(OrgError::conflict(
                        "This file changed on disk; reload it before saving",
                        None,
                    ));
                }
            }
            None => {
                if path.exists() {
                    return Err(OrgError::conflict(
                        "This file already exists; reload it before saving",
                        None,
                    ));
                }
            }
        }
    }

    // The editor holds LF; restore the file's original ending and BOM.
    let normalized = text.replace("\r\n", "\n");
    let body = if line_ending == "\r\n" {
        normalized.replace('\n', "\r\n")
    } else {
        normalized
    };
    let mut bytes = Vec::with_capacity(body.len() + 3);
    if bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(body.as_bytes());

    let name = path
        .file_name()
        .ok_or_else(|| OrgError::invalid("A file needs a name"))?;
    let parent = path
        .parent()
        .ok_or_else(|| OrgError::invalid("A file needs a folder"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{}.kite-tmp-{stamp}", name.to_string_lossy()));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| OrgError::storage(e.to_string()))?;
        f.write_all(&bytes)
            .map_err(|e| OrgError::storage(e.to_string()))?;
        f.sync_all().map_err(|e| OrgError::storage(e.to_string()))?;
    }
    if let Ok(meta) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    #[cfg(windows)]
    if path.exists() {
        // Windows won't rename over an existing file; the guarded hash above
        // already decided this save is allowed.
        let _ = fs::remove_file(path);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(OrgError::storage(e.to_string()));
    }
    let meta = fs::metadata(path).map_err(|e| OrgError::storage(e.to_string()))?;
    Ok(EditorSaved {
        mtime_ms: mtime_ms(&meta),
        hash: hash_bytes(&bytes),
    })
}

/// Rename one file. Refuses to replace something that already exists.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    if !from.is_file() {
        return Err(OrgError::invalid(
            "Only files can be renamed from the editor right now",
        ));
    }
    if to.exists() {
        return Err(OrgError::conflict(
            "A file or folder with that name already exists",
            None,
        ));
    }
    fs::rename(from, to).map_err(|e| OrgError::storage(e.to_string()))
}

/// Delete one file. Folders are not deleted recursively from the editor.
pub fn delete(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(OrgError::invalid(
            "Only files can be deleted from the editor right now",
        ));
    }
    fs::remove_file(path).map_err(|e| OrgError::storage(e.to_string()))
}

/// Create one folder.
pub fn mkdir(path: &Path) -> Result<()> {
    if path.exists() {
        return Err(OrgError::conflict(
            "Something with that name already exists",
            None,
        ));
    }
    fs::create_dir(path).map_err(|e| OrgError::storage(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("kite-editor-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn read_hash_and_save_roundtrip() {
        let d = dir("roundtrip");
        let p = d.join("a.txt");
        fs::write(&p, "hello\n").unwrap();
        let f = read(&p, "a.txt").unwrap();
        assert_eq!(f.text.as_deref(), Some("hello\n"));
        assert!(!f.read_only);
        assert_eq!(f.hash, hash_bytes(b"hello\n"));

        let saved = write(&p, "hello world\n", Some(&f.hash), "\n", false, false).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello world\n");
        assert_eq!(saved.hash, hash_bytes(b"hello world\n"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_changed_on_disk_is_a_conflict() {
        let d = dir("conflict");
        let p = d.join("a.txt");
        fs::write(&p, "one").unwrap();
        let f = read(&p, "a.txt").unwrap();
        fs::write(&p, "external").unwrap();
        assert!(matches!(
            write(&p, "mine", Some(&f.hash), "\n", false, false),
            Err(OrgError::Conflict { .. })
        ));
        assert_eq!(fs::read_to_string(&p).unwrap(), "external");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_file_is_created_but_not_overwritten() {
        let d = dir("new");
        let p = d.join("new.txt");
        write(&p, "first", None, "\n", false, false).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "first");
        assert!(matches!(
            write(&p, "second", None, "\n", false, false),
            Err(OrgError::Conflict { .. })
        ));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn binary_files_open_read_only() {
        let d = dir("binary");
        let p = d.join("a.bin");
        fs::write(&p, [0u8, 1, 2, 3]).unwrap();
        let f = read(&p, "a.bin").unwrap();
        assert!(f.binary && f.read_only);
        assert!(f.text.is_none());
        assert!(f.notice.is_some());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn crlf_and_bom_are_preserved() {
        let d = dir("crlf");
        let p = d.join("a.txt");
        fs::write(&p, b"\xEF\xBB\xBFa\r\nb\r\n").unwrap();
        let f = read(&p, "a.txt").unwrap();
        assert_eq!(f.text.as_deref(), Some("a\nb\n"));
        assert_eq!(f.line_ending, "\r\n");
        assert!(f.bom);

        write(&p, "a\nc\n", Some(&f.hash), &f.line_ending, f.bom, false).unwrap();
        let bytes = fs::read(&p).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(&bytes[3..], b"a\r\nc\r\n");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rename_mkdir_and_delete_are_single_items() {
        let d = dir("ops");
        let a = d.join("a.txt");
        fs::write(&a, "x").unwrap();
        let sub = d.join("src");
        mkdir(&sub).unwrap();
        assert!(sub.is_dir());
        assert!(matches!(mkdir(&sub), Err(OrgError::Conflict { .. })));

        let b = d.join("b.txt");
        rename(&a, &b).unwrap();
        assert!(!a.exists() && b.exists());

        delete(&b).unwrap();
        assert!(!b.exists());
        assert!(matches!(delete(&sub), Err(OrgError::Invalid { .. })));
        let _ = fs::remove_dir_all(&d);
    }
}

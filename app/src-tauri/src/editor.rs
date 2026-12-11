//! Kite Code: launch the bundled native GPUI editor.
//!
//! The editor is a separate app (`Kite Code.app`) embedded in `Kite.app`. This module only
//! resolves the folder a task/project should open and starts the editor with it; files, LSP,
//! terminal, git and search all run inside the native editor.
//!
//! The native editor enforces its own single instance: when it is already running, the new
//! process forwards the path over its local socket, the running window opens the folder and
//! comes to the front, and the new process exits.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use org_core::{Id, OrgError};
use tauri::{AppHandle, Manager};

use crate::org::OrgState;

type R<T> = Result<T, OrgError>;

/// Folder under `Kite.app/Contents/Resources` that holds the nested app.
const EDITOR_DIR: &str = "KiteCode";
const EDITOR_APP: &str = "Kite Code.app";
const EDITOR_BIN: &str = "Contents/MacOS/lapce";

/// The editor executable: `KITE_CODE_BIN` while developing, otherwise the bundled app.
fn editor_bin(app: &AppHandle) -> R<PathBuf> {
    if let Ok(path) = std::env::var("KITE_CODE_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(OrgError::invalid(format!(
            "KITE_CODE_BIN is not a file: {}",
            path.display()
        )));
    }

    let resources = app
        .path()
        .resource_dir()
        .map_err(|e| OrgError::storage(e.to_string()))?;
    let bin = resources
        .join(EDITOR_DIR)
        .join(EDITOR_APP)
        .join(EDITOR_BIN);
    if bin.is_file() {
        Ok(bin)
    } else {
        Err(OrgError::not_found(format!(
            "The Kite Code editor is missing from this build ({})",
            bin.display()
        )))
    }
}

fn require_dir(dir: Option<String>, missing: &str) -> R<PathBuf> {
    let dir = dir.ok_or_else(|| OrgError::invalid(missing))?;
    if !Path::new(&dir).is_dir() {
        return Err(OrgError::not_found("That folder is no longer on disk"));
    }
    Ok(PathBuf::from(dir))
}

/// A task's worktree, with the same checks the old editor window used.
fn task_dir(app: &AppHandle, task_id: Id) -> R<PathBuf> {
    let task = app.state::<OrgState>().store().task(&task_id)?;
    require_dir(
        task.worktree_path.clone(),
        "This task hasn't started in a worktree yet",
    )
}

/// A project's repository folder (falling back to its company's repository).
fn project_dir(app: &AppHandle, project_id: Id) -> R<PathBuf> {
    let store = app.state::<OrgState>().store().clone();
    let project = store.project(&project_id)?;
    let dir = project.repo_path.clone().or_else(|| {
        store
            .org(&project.org_id)
            .ok()
            .and_then(|org| org.repo_path.clone())
    });
    require_dir(
        dir,
        "This project and its company have no repository folder",
    )
}

/// Start the native editor on `dir` and return immediately. The editor is detached from Kite:
/// quitting Kite leaves it open.
fn launch(app: &AppHandle, dir: &Path) -> R<()> {
    let bin = editor_bin(app)?;
    let mut command = Command::new(&bin);
    command
        .arg(dir)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group: closing Kite (or its terminal) does not signal the editor.
        command.process_group(0);
    }

    let mut child = command
        .spawn()
        .map_err(|e| OrgError::storage(format!("Couldn't launch Kite Code: {e}")))?;
    // Reap the forwarding process; the editor itself keeps running.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open (or focus) the native editor on a task's worktree.
#[tauri::command]
pub fn rust_editor_window_open(app: AppHandle, task_id: Id) -> R<()> {
    let dir = task_dir(&app, task_id)?;
    launch(&app, &dir)
}

/// Open (or focus) the native editor on a project's repository folder.
#[tauri::command]
pub fn rust_editor_project_window_open(app: AppHandle, project_id: Id) -> R<()> {
    let dir = project_dir(&app, project_id)?;
    launch(&app, &dir)
}

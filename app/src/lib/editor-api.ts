// Kite Code: launch the native GPUI editor on a task worktree or a project repository.
// The editor is a separate app (bundled inside Kite.app), so there is no IPC surface
// beyond the folder it opens. Errors are OrgError objects ({ kind, message }), shown with
// `orgErrorMessage`.

import { invoke } from '@tauri-apps/api/core';

/** Open (or focus) the editor on a task's worktree. */
export const openEditorWindow = (taskId: string) =>
  invoke<void>('rust_editor_window_open', { taskId });

/** Open (or focus) the editor on a project's repository folder. */
export const openEditorProjectWindow = (projectId: string) =>
  invoke<void>('rust_editor_project_window_open', { projectId });

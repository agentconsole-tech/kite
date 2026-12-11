import { invoke } from '@tauri-apps/api/core';

/** Folder holding Kite's log files (rotated daily, 7 kept). */
export function logsDir(): Promise<string> {
  return invoke<string>('rust_logs_dir');
}

/** Write a redacted log bundle (newest 5 MB) and return its path. */
export function createLogBundle(): Promise<string> {
  return invoke<string>('rust_logs_bundle');
}

/** Send a frontend error into the Rust log. Never throws. */
export function logFrontend(level: 'error' | 'warn' | 'info', message: string, context?: string): void {
  invoke('rust_log_frontend', { level, message, context: context ?? null }).catch(() => {});
}

/** Forward uncaught errors and unhandled promise rejections to the log. */
export function installFrontendErrorLogging(): void {
  window.addEventListener('error', (e) => {
    const where = e.filename ? `${e.filename}:${e.lineno}:${e.colno}` : undefined;
    logFrontend('error', e.message || String(e.error), [where, e.error?.stack].filter(Boolean).join('\n') || undefined);
  });
  window.addEventListener('unhandledrejection', (e) => {
    const reason = e.reason instanceof Error ? e.reason : new Error(String(e.reason));
    logFrontend('error', `Unhandled rejection: ${reason.message}`, reason.stack);
  });
}

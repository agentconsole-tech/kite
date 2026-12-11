// Voice input's shared front end: one live status (Rust's `VoiceStatus`, kept
// current by `voice:status` events) for Brain Settings' Voice row, the mic
// button and Talk, plus the download that tells you when the model arrives
// (a toast, even if the screen that started it has closed). Rust computes the
// state and its wording; this file only subscribes, starts and waits.

import { useEffect, useState } from "react";
import { downloadVoiceModel, onVoiceStatus, removeVoiceModel, voiceStatus, type VoiceStatus } from "./brain-api";
import { useToastStore } from "../stores/toast-store";

/** Live voice status: fetched on mount, then updated by every `voice:status` event. Null until the first answer. */
export function useVoiceStatus(): VoiceStatus | null {
  const [status, setStatus] = useState<VoiceStatus | null>(null);
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | null = null;
    voiceStatus()
      .then((s) => alive && setStatus(s))
      .catch(() => {});
    onVoiceStatus((s) => alive && setStatus(s)).then((u) => {
      if (alive) unlisten = u;
      else u();
    });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  // "Starting" turns into "ready" without an event (the server just begins
  // answering), so look again every 1.5 s, only while it's starting.
  const starting = status?.state === "starting";
  useEffect(() => {
    if (!starting) return;
    const id = setInterval(() => {
      voiceStatus().then(setStatus).catch(() => {});
    }, 1500);
    return () => clearInterval(id);
  }, [starting]);

  return status;
}

/**
 * Downloads the voice model and says how it went in a toast: "Voice model
 * downloaded" or the failure. Resolves with the final status; throws on failure.
 */
export async function startVoiceDownload(): Promise<VoiceStatus> {
  const toast = useToastStore.getState().show;
  try {
    const s = await downloadVoiceModel();
    toast({ kind: "success", title: "Voice model downloaded", body: "Voice input is ready. Press the mic to talk." });
    return s;
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    toast({ kind: "error", title: "Voice model download failed", body: msg });
    throw new Error(msg);
  }
}

/** Deletes the downloaded model, with a toast; resolves with the new status. */
export async function removeVoiceModelWithToast(): Promise<VoiceStatus> {
  const s = await removeVoiceModel();
  useToastStore.getState().show({ kind: "info", title: "Voice model removed", body: "It downloads again the next time you use the mic." });
  return s;
}

/**
 * Makes voice ready to transcribe: fails at once if this build has no voice
 * server, downloads the model if it's missing (`onDownloadStart` fires first;
 * the toast and `useVoiceStatus` show progress), then waits up to 30 s for the
 * server. Throws with a sentence to show if voice can't start.
 */
export async function prepareVoice(onDownloadStart?: () => void): Promise<void> {
  let s = await voiceStatus();
  if (s.state === "unavailable") throw new Error(s.detail);
  if (s.state === "downloading") throw new Error("the voice model is still downloading. Try again when it's done");
  if (s.state === "not_downloaded" || s.state === "failed") {
    onDownloadStart?.();
    s = await startVoiceDownload();
  }
  const start = Date.now();
  while (s.state !== "ready") {
    if (Date.now() - start > 30000) throw new Error("the voice server didn't start. Restart Kite and try again");
    await new Promise((r) => setTimeout(r, 400));
    s = await voiceStatus();
  }
}

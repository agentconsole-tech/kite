// IPC wrappers for Brain. Chat, memory, goals and reminders run inside
// Kite (app/src-tauri/src/brain.rs → ../brain/runtime), so every call is an
// `invoke`. Speech-to-text is the exception: it runs in the bundled voice
// sidecar (app/src-tauri/src/voice.rs) and is reached over HTTP.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Message, ModelSettings, Proactive, Role } from "../types/brain";

const VOICE_API = import.meta.env.VITE_VOICE_API_URL ?? "http://127.0.0.1:8787";

interface ServerMessage {
  id: string;
  role: Role;
  content: string;
  created_at: string;
}

interface ErrorResponse {
  error: string;
}

function toClientMessage(m: ServerMessage): Message {
  return {
    id: m.id,
    role: m.role,
    text: m.content,
    time: new Date(m.created_at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }),
  };
}

export async function fetchThread(): Promise<Message[]> {
  const messages = await invoke<ServerMessage[]>("rust_brain_messages");
  return messages.map(toClientMessage);
}

/** Sends one message without streaming; resolves with the updated thread. */
export async function sendMessage(content: string, orgId?: string): Promise<Message[]> {
  await invoke("rust_brain_send", { content, orgId: orgId ?? null });
  return fetchThread();
}

export interface StreamHandlers {
  /** A raw fragment of model output — `<think>...</think>` reasoning included, not yet stripped. */
  onToken: (fragment: string) => void;
  /** A canned confirmation (reminder/task/mention reply) that arrived whole, never streamed token-by-token. */
  onFinal: (text: string) => void;
  /** Generation finished and the reply is already persisted. */
  onDone: () => void;
  onError: (message: string) => void;
}

type Reply = { kind: "final"; text: string } | { kind: "done" };

/**
 * Sends one message; the reply streams in as `brain:token` events while
 * `rust_brain_send` runs, and the command resolves once it's saved. With
 * `orgId`, Brain answers with a fresh snapshot of that org and its Ledger.
 */
export async function streamMessage(content: string, handlers: StreamHandlers, orgId?: string): Promise<void> {
  const unlisten = await listen<string>("brain:token", (e) => handlers.onToken(e.payload));
  try {
    const reply = await invoke<Reply>("rust_brain_send", { content, orgId: orgId ?? null });
    if (reply.kind === "final") handlers.onFinal(reply.text);
    else handlers.onDone();
  } catch (err) {
    handlers.onError(String(err));
  } finally {
    unlisten();
  }
}

/**
 * Asks Brain to write today's brief from `orgId`'s live snapshot. The reply
 * streams like any other; nothing is saved as a user message.
 */
export async function streamDailyBrief(orgId: string, handlers: StreamHandlers): Promise<void> {
  const unlisten = await listen<string>("brain:token", (e) => handlers.onToken(e.payload));
  try {
    const reply = await invoke<Reply>("rust_brain_daily_brief", { orgId });
    if (reply.kind === "final") handlers.onFinal(reply.text);
    else handlers.onDone();
  } catch (err) {
    handlers.onError(String(err));
  } finally {
    unlisten();
  }
}

/**
 * Subscribes to messages Brain posts on its own (a fired reminder, a goal
 * nudge). Each arrives after it's saved, so a listener can just refetch the
 * thread. Resolves to the unlisten function.
 */
export function onProactive(handler: (message: Proactive) => void): Promise<() => void> {
  return listen<Proactive>("brain:message", (e) => handler(e.payload));
}

/** Brain's model settings and the choices the agent CLI offers. */
export function fetchModelSettings(): Promise<ModelSettings> {
  return invoke<ModelSettings>("rust_brain_model_settings");
}

/** Saves the reply and background models (`""` = CLI default); resolves with the saved settings. */
export function saveModelSettings(reply: string, background: string): Promise<ModelSettings> {
  return invoke<ModelSettings>("rust_brain_set_models", { reply, background });
}

/** 16kHz mono f32 PCM → text, via the voice sidecar. */
export async function transcribeAudio(samples: Float32Array): Promise<string> {
  // `samples.buffer` is typed `ArrayBufferLike` (could be a SharedArrayBuffer),
  // which newer TypeScript's stricter `BodyInit` typings reject — so copy into
  // a fresh, plain-`ArrayBuffer`-backed `Uint8Array` before `fetch`.
  const body = Uint8Array.from(new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength));
  let res: Response;
  try {
    res = await fetch(`${VOICE_API}/api/transcribe`, {
      method: "POST",
      headers: { "Content-Type": "application/octet-stream" },
      body,
    });
  } catch {
    throw new Error("The voice sidecar isn't running");
  }
  if (!res.ok) {
    const data = (await res.json().catch(() => null)) as ErrorResponse | null;
    throw new Error(data?.error ?? `Voice sidecar returned ${res.status}`);
  }
  const data = (await res.json()) as { text: string };
  return data.text;
}

export interface ModelStats {
  loaded: boolean;
  size_mb: number;
}

export interface Stats {
  cpu_percent: number;
  memory_mb: number;
  num_cpus: number;
  stt: ModelStats;
  // Chat runs on the installed agent CLI (Claude Code), not a local model —
  // `loaded` just means "an agent CLI was found" and `size_mb` is always 0.
  llm: ModelStats;
}

interface VoiceStats {
  stt: ModelStats;
}

/**
 * CPU/RAM are Kite's own process (where Brain runs); `stt` comes from
 * the voice sidecar and reads as not loaded when it isn't running.
 */
export async function fetchStats(): Promise<Stats> {
  const [brain, voice] = await Promise.all([
    invoke<Omit<Stats, "stt">>("rust_brain_stats"),
    fetch(`${VOICE_API}/api/stats`)
      .then((r) => (r.ok ? (r.json() as Promise<VoiceStats>) : null))
      .catch(() => null),
  ]);
  return { ...brain, stt: voice?.stt ?? { loaded: false, size_mb: 0 } };
}

export async function resetThread(): Promise<void> {
  await invoke("rust_brain_reset");
}

/** Where voice stands; Rust decides (`voice.rs` `VoicePhase`). */
export type VoicePhase = "ready" | "starting" | "downloading" | "failed" | "not_downloaded" | "unavailable";

/**
 * Voice's status, display-ready from Rust: `label` is the short line
 * ("Downloaded · 239 MB", "Downloading… 42%"), `detail` the sentence under it.
 */
export interface VoiceStatus {
  state: VoicePhase;
  label: string;
  detail: string;
  /** 0–100 while downloading, else null. */
  percent: number | null;
  size_mb: number;
  /** The one-time download's size (MB). */
  download_mb: number;
  model_dir: string | null;
  /** The model is Kite's own download, so Remove applies. */
  removable: boolean;
}

/** Voice's status now (and restarts a sidecar that exited). */
export function voiceStatus(): Promise<VoiceStatus> {
  return invoke<VoiceStatus>("rust_voice_status");
}

/** Calls `cb` with every `voice:status` Rust emits (download progress, done, failed, removed). */
export function onVoiceStatus(cb: (s: VoiceStatus) => void): Promise<() => void> {
  return listen<VoiceStatus>("voice:status", (e) => cb(e.payload));
}

/** Downloads the voice model once (into app data); resolves with the status when done. */
export function downloadVoiceModel(): Promise<VoiceStatus> {
  return invoke<VoiceStatus>("rust_voice_download_model");
}

/** Deletes Kite's downloaded voice model and stops the voice server. */
export function removeVoiceModel(): Promise<VoiceStatus> {
  return invoke<VoiceStatus>("rust_voice_remove_model");
}

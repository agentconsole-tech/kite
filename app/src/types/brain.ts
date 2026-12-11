export type Role = "user" | "assistant";

export interface Message {
  id: string;
  role: Role;
  text: string;
  time: string;
  // Only set while a reply is arriving via `streamMessage` - `text` is the
  // raw model output as it's generated (may contain an in-progress or
  // finished `<think>...</think>` block; `MessageBubble` splits that out
  // for display), not yet the final persisted, thinking-stripped content.
  streaming?: boolean;
}

export type BrainState = "idle" | "listening" | "thinking" | "replying";

/** A message Brain posted on its own (`brain:message`). */
export interface Proactive {
  kind: "reminder" | "goal";
  text: string;
}

/** One model Brain can use (`""` id = the agent CLI's own default). */
export interface ModelChoice {
  id: string;
  label: string;
  note: string | null;
}

/** Brain → Settings (`brain_runtime::ModelSettings`). */
export interface ModelSettings {
  /** The agent CLI in use; null when none is installed. */
  agent: string | null;
  /** Model for chat replies and the Daily brief. */
  reply: string;
  /** Model for the reminder check, memory and messages Brain sends on its own. */
  background: string;
  options: ModelChoice[];
}

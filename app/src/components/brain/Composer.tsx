// Brain's composer: auto-growing textarea, mic toggle, send. Enter sends,
// Shift+Enter adds a line. The mic shows the voice model's state: a dot while
// it isn't downloaded, a filling ring while it downloads, and a tooltip saying
// what pressing it will do.
import { useEffect, useRef, type CSSProperties, type ChangeEvent, type KeyboardEvent } from "react";
import type { VoiceStatus } from "../../lib/brain-api";
import { ArrowUp, Mic } from "lucide-react";

interface ComposerProps {
  value: string;
  onChange: (v: string) => void;
  onSend: () => void;
  disabled?: boolean;
  listening: boolean;
  onToggleListening: () => void;
  /** Voice model status (Rust's), for the mic's look and tooltip; null while unknown. */
  voice?: VoiceStatus | null;
  /** Focus the textarea whenever this turns true (the Ask bar opening). */
  focusWhen?: boolean;
}

/** The message box under Brain's thread. */
export default function Composer({
  value,
  onChange,
  onSend,
  disabled,
  listening,
  onToggleListening,
  voice,
  focusWhen,
}: ComposerProps) {
  const areaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (focusWhen) areaRef.current?.focus();
  }, [focusWhen]);

  function handleChange(e: ChangeEvent<HTMLTextAreaElement>) {
    onChange(e.target.value);
    autoGrow();
  }

  function handleKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      if (value.trim() && !disabled) onSend();
    }
  }

  function autoGrow() {
    const el = areaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 168) + "px";
  }

  const downloading = voice?.state === "downloading";
  const needsModel = voice?.state === "not_downloaded" || voice?.state === "failed";
  const micTitle = listening
    ? "Stop and transcribe"
    : downloading
      ? `Voice model: ${voice.label}`
      : needsModel
        ? `Voice input: downloads the voice model first (~${Math.round(voice.download_mb)} MB, once)`
        : voice?.state === "unavailable"
          ? `Voice input: ${voice.detail}`
          : voice?.state === "starting"
            ? "Voice input: starting…"
            : "Voice input";
  const micClass =
    "composer-mic" +
    (listening ? " composer-mic-active" : "") +
    (downloading ? " composer-mic-downloading" : "") +
    (needsModel ? " composer-mic-dot" : "");

  return (
    <div className={"composer" + (listening ? " composer-listening" : "")}>
      <button
        className={micClass}
        onClick={onToggleListening}
        disabled={downloading}
        title={micTitle}
        aria-label={micTitle}
        style={downloading ? ({ "--voice-pct": voice.percent ?? 0 } as CSSProperties) : undefined}
        type="button"
      >
        <Mic size={16} strokeWidth={2} />
      </button>
      <textarea
        ref={areaRef}
        value={value}
        rows={1}
        placeholder={listening ? "Listening…" : "Ask Brain anything…"}
        onChange={handleChange}
        onKeyDown={handleKeyDown}
      />
      <button
        className="composer-send"
        disabled={!value.trim() || disabled}
        onClick={onSend}
        title="Send"
        type="button"
      >
        <ArrowUp size={16} strokeWidth={2.5} />
      </button>
    </div>
  );
}

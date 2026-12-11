// Brain → Settings drawer: which model writes replies and which runs the
// background steps (reminder check, memory, messages Brain sends itself).
// Rust supplies the choices (the agent CLI's own model list) and saves the
// pick in brain.sqlite3; it applies from the next call. The Voice row shows
// whether the speech model is downloaded (live, from `useVoiceStatus`) with
// Download / Retry / Remove. Drawer styles are shared in brain.css.

import { useEffect, useState } from "react";
import { Download, Loader2, Mic, RotateCw, Trash2, X } from "lucide-react";
import { fetchModelSettings, saveModelSettings } from "../../lib/brain-api";
import type { ModelChoice, ModelSettings } from "../../types/brain";
import { removeVoiceModelWithToast, startVoiceDownload, useVoiceStatus } from "../../lib/voice";

/** Brain Settings' Voice row: model status, live download progress, and its actions. */
function VoiceSection() {
  const voice = useVoiceStatus();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }

  if (!voice) return null;
  const tone = voice.state === "ready" ? "ok" : voice.state === "failed" || voice.state === "unavailable" ? "bad" : "wait";
  return (
    <section className="voice-setting" aria-label="Voice input">
      <div className="voice-setting-head">
        <span className="voice-setting-title">
          <Mic size={13} strokeWidth={2} /> Voice
        </span>
        <span className={`voice-setting-badge voice-setting-${tone}`}>
          {(voice.state === "downloading" || voice.state === "starting") && <Loader2 size={11} className="voice-spin" />}
          {voice.label}
        </span>
      </div>
      {voice.percent !== null && (
        <div className="voice-progress" role="progressbar" aria-valuenow={Math.floor(voice.percent)} aria-valuemin={0} aria-valuemax={100}>
          <div style={{ width: `${voice.percent}%` }} />
        </div>
      )}
      <small>{voice.detail}</small>
      {voice.model_dir && voice.state !== "downloading" && (
        <small className="voice-setting-path" title={voice.model_dir}>
          {voice.model_dir}
        </small>
      )}
      <div className="voice-setting-actions">
        {(voice.state === "not_downloaded" || voice.state === "failed") && (
          <button className="voice-btn voice-btn-primary" disabled={busy} onClick={() => run(startVoiceDownload)}>
            {voice.state === "failed" ? <RotateCw size={12} /> : <Download size={12} />}
            {voice.state === "failed" ? "Try again" : `Download (~${Math.round(voice.download_mb)} MB)`}
          </button>
        )}
        {voice.removable && (voice.state === "ready" || voice.state === "starting") && (
          <button className="voice-btn" disabled={busy} onClick={() => run(removeVoiceModelWithToast)}>
            <Trash2 size={12} /> Remove model
          </button>
        )}
      </div>
      {error && <p className="brain-drawer-error">{error}</p>}
    </section>
  );
}

function optionLabel(o: ModelChoice) {
  return o.note ? `${o.label} (${o.note})` : o.label;
}

/** The Settings drawer; `onClose` hides it. Loads on mount, saves on change. */
export default function SettingsPanel({ onClose }: { onClose: () => void }) {
  const [settings, setSettings] = useState<ModelSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  useEffect(() => {
    fetchModelSettings()
      .then(setSettings)
      .catch((e) => setError(String(e)));
  }, []);

  async function save(reply: string, background: string) {
    setError(null);
    setSaved(false);
    try {
      setSettings(await saveModelSettings(reply, background));
      setSaved(true);
    } catch (e) {
      setError(String(e));
    }
  }

  const locked = !settings?.agent;

  return (
    <aside className="brain-drawer" aria-label="Brain settings">
      <div className="brain-drawer-head">
        <span>Settings</span>
        <button className="icon-btn" onClick={onClose} title="Close" aria-label="Close settings">
          <X size={14} strokeWidth={2} />
        </button>
      </div>
      {settings && locked && <p className="brain-drawer-hint">No agent CLI is installed, so there's no model to choose.</p>}
      {settings && (
        <>
          <label className="settings-field">
            <span>Replies</span>
            <select value={settings.reply} disabled={locked} onChange={(e) => save(e.target.value, settings.background)}>
              {settings.options.map((o) => (
                <option key={o.id || "default"} value={o.id}>
                  {optionLabel(o)}
                </option>
              ))}
            </select>
            <small>What you read in chat and the Daily brief.</small>
          </label>
          <label className="settings-field">
            <span>Background</span>
            <select value={settings.background} disabled={locked} onChange={(e) => save(settings.reply, e.target.value)}>
              {settings.options.map((o) => (
                <option key={o.id || "default"} value={o.id}>
                  {optionLabel(o)}
                </option>
              ))}
            </select>
            <small>Reminder check, memory and check-ins. A fast model keeps chat quick.</small>
          </label>
          <p className="brain-drawer-hint">Applies from the next message. Plain messages make one call; Brain only checks for a reminder when you mention a time or ask to be messaged.</p>
        </>
      )}
      <VoiceSection />
      {saved && <p className="brain-drawer-hint">Saved.</p>}
      {error && <p className="brain-drawer-error">{error}</p>}
    </aside>
  );
}

// Brain inside the Ask bar (⌘L): the single chat thread with Brain (streamed
// replies, mic, Daily brief from the active company), the Settings drawer and
// the company cockpit. Brain is the app's one assistant; it has no page of its
// own. Messages Brain posts on its own arrive as `brain:message` pushes, not by
// polling. The Ask bar keeps this mounted while closed so a reply still
// streams in.
import { useEffect, useRef, useState } from "react";
import { Building2, RotateCcw, Settings, Sunrise, X } from "lucide-react";
import Mascot from "./Mascot";
import MessageBubble from "./MessageBubble";
import Composer from "./Composer";
import StatsBar from "./StatsBar";
import SettingsPanel from "./SettingsPanel";
import CompanyBuilder from "./CompanyBuilder";
import { fetchThread, onProactive, resetThread, streamDailyBrief, streamMessage, transcribeAudio } from "../../lib/brain-api";
import { prepareVoice, useVoiceStatus } from "../../lib/voice";
import { VoiceRecorder } from "../../lib/brain-voice";
import { nowTime } from "../../lib/brain-mock";
import { useOrgUiStore } from "../../stores/org-ui-store";
import type { BrainState, Message } from "../../types/brain";
import "../../styles/brain.css";

function makeId() {
  return Math.random().toString(36).slice(2, 10);
}

const prompts = [
  "Explain this error like I'm debugging at 2am",
  "Give this paragraph a sharper edit",
  "What's a better name for this?",
];

// Typed into Brain's composer, this opens the company cockpit with the brief
// already answered instead of starting a normal chat. It matches anywhere in
// the sentence so "I want to build a company..." works too.
const SETUP_ASK = /\b(?:build|start|create|launch|set up|run|hire)\b[\s\S]*\b(?:company|business|startup|team|agents?)\b/i;

/**
 * Brain's chat, rendered inside the Ask bar. `open` is whether the bar is on
 * screen (focuses the composer, runs the stats poll, takes Escape); `onClose`
 * hides the bar. Escape closes the Settings drawer first, then the bar; the
 * company cockpit handles its own Escape.
 */
export function BrainPanel({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [ready, setReady] = useState(false);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  const [isTyping, setIsTyping] = useState(false);
  const [listening, setListening] = useState(false);
  const voice = useVoiceStatus();
  // The Settings drawer.
  const [drawer, setDrawer] = useState<"settings" | null>(null);
  // The company cockpit (Brain designs and hires a team).
  const [builder, setBuilder] = useState(false);
  // A company request typed into Brain's composer, answered in the cockpit.
  const [builderBrief, setBuilderBrief] = useState<string | null>(null);

  const openBuilder = (brief?: string) => {
    setBuilderBrief(brief ?? null);
    setBuilder(true);
  };
  // Mirrors isTyping for the push listener, which is subscribed once.
  const typingRef = useRef(false);
  typingRef.current = isTyping;
  const scrollRef = useRef<HTMLDivElement>(null);
  const recorderRef = useRef<VoiceRecorder | null>(null);
  const activeOrgId = useOrgUiStore((s) => s.activeOrgId);

  const hasMessages = messages.length > 0;

  // Escape: drawer first, then the bar. The cockpit closes itself on Escape.
  useEffect(() => {
    if (!open || builder) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      if (drawer) setDrawer(null);
      else onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, builder, drawer, onClose]);

  // Closing the bar mid-recording stops the mic without transcribing.
  useEffect(() => {
    if (open || !recorderRef.current) return;
    const recorder = recorderRef.current;
    recorderRef.current = null;
    setListening(false);
    recorder.stop().catch(() => {});
  }, [open]);
  const brainState: BrainState = listening ? "listening" : isTyping ? "thinking" : "idle";

  useEffect(() => {
    let cancelled = false;
    fetchThread()
      .then((msgs) => {
        if (!cancelled) setMessages(msgs);
      })
      .catch((err) => console.error("failed to load Brain thread", err))
      .finally(() => {
        if (!cancelled) setReady(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: scrollRef.current.scrollHeight, behavior: "smooth" });
  }, [messages.length, isTyping]);

  // Brain can message first (a reminder firing, a quiet goal). Rust pushes
  // `brain:message` once it's saved, so refetch then. Mid-send the push is
  // skipped: the reply's own onDone refetch picks it up without clobbering
  // the optimistic bubbles.
  useEffect(() => {
    if (!ready) return;
    const unlisten = onProactive(() => {
      if (typingRef.current) return;
      fetchThread()
        .then(setMessages)
        .catch(() => {});
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [ready]);

  // The voice model (~250 MB) ships separately; the first mic press downloads
  // it. Progress shows on the mic and in Settings, a toast says when it's in,
  // and a line in the thread says what's happening.
  async function ensureVoiceModel(): Promise<boolean> {
    const say = (text: string) => setMessages((prev) => [...prev, { id: makeId(), role: "assistant", text, time: nowTime() }]);
    let downloaded = false;
    try {
      await prepareVoice(() => {
        downloaded = true;
        say(`Downloading the voice model (~${Math.round(voice?.download_mb ?? 240)} MB, one time). Progress is on the mic and in Settings; I'll let you know when it's ready.`);
      });
      if (downloaded) say("Voice model downloaded. Listening now.");
      return true;
    } catch (err) {
      say(`Couldn't set up voice: ${err instanceof Error ? err.message : "something went wrong."}`);
      return false;
    }
  }

  async function toggleListening() {
    if (!listening) {
      if (!(await ensureVoiceModel())) return;
      try {
        const recorder = new VoiceRecorder();
        await recorder.start();
        recorderRef.current = recorder;
        setListening(true);
      } catch (err) {
        console.error("couldn't start microphone", err);
        const detail = err instanceof Error ? err.message : "Something went wrong starting the microphone.";
        setMessages((prev) => [
          ...prev,
          { id: makeId(), role: "assistant", text: `Couldn't start the microphone — ${detail}`, time: nowTime() },
        ]);
      }
      return;
    }

    setListening(false);
    const recorder = recorderRef.current;
    recorderRef.current = null;
    if (!recorder) return;

    try {
      const samples = await recorder.stop();
      const text = await transcribeAudio(samples);
      if (text) setDraft((prev) => (prev ? `${prev} ${text}` : text));
    } catch (err) {
      const detail = err instanceof Error ? err.message : "Something went wrong transcribing that.";
      setMessages((prev) => [
        ...prev,
        { id: makeId(), role: "assistant", text: `Couldn't transcribe that — ${detail}`, time: nowTime() },
      ]);
    }
  }

  async function reset() {
    try {
      await resetThread();
      setMessages([]);
    } catch (err) {
      console.error("failed to reset thread", err);
    }
    setDraft("");
    setIsTyping(false);
  }

  async function send(textOverride?: string) {
    const text = (textOverride ?? draft).trim();
    if (!text) return;
    if (!textOverride && SETUP_ASK.test(text)) {
      setDraft("");
      openBuilder(text);
      return;
    }

    setListening(false);
    const optimisticUser: Message = { id: makeId(), role: "user", text, time: nowTime() };
    const assistantId = makeId();
    const optimisticAssistant: Message = { id: assistantId, role: "assistant", text: "", time: nowTime(), streaming: true };
    setMessages((prev) => [...prev, optimisticUser, optimisticAssistant]);
    setDraft("");
    setIsTyping(true);

    const patchAssistant = (patch: Partial<Message>) => {
      setMessages((prev) => prev.map((m) => (m.id === assistantId ? { ...m, ...patch } : m)));
    };

    let raw = "";
    try {
      await streamMessage(text, {
        onToken: (fragment) => {
          raw += fragment;
          patchAssistant({ text: raw });
        },
        onFinal: (finalText) => patchAssistant({ text: finalText, streaming: false }),
        onDone: () => {
          patchAssistant({ streaming: false });
          // Reconcile client-side placeholder ids/timestamps with the
          // persisted episodes now that generation is done. This also picks
          // up anything Brain posted on its own mid-send (the push listener
          // skips while typing).
          fetchThread()
            .then(setMessages)
            .catch(() => {});
        },
        onError: (message) => patchAssistant({ text: `Couldn't get a reply — ${message}`, streaming: false }),
      }, activeOrgId ?? undefined);
    } catch (err) {
      const detail = err instanceof Error ? err.message : "Something went wrong reaching Brain.";
      patchAssistant({ text: `Couldn't get a reply — ${detail}`, streaming: false });
    } finally {
      setIsTyping(false);
    }
  }

  // A brief is Brain speaking first: no user bubble, and Rust saves only the
  // assistant's reply. Facts come from the org snapshot, so this needs an
  // active company; without one there is nothing to summarise.
  async function brief() {
    if (!activeOrgId) return;

    setListening(false);
    const assistantId = makeId();
    setMessages((prev) => [...prev, { id: assistantId, role: "assistant", text: "", time: nowTime(), streaming: true }]);
    setIsTyping(true);

    const patchAssistant = (patch: Partial<Message>) => {
      setMessages((prev) => prev.map((m) => (m.id === assistantId ? { ...m, ...patch } : m)));
    };

    let raw = "";
    try {
      await streamDailyBrief(activeOrgId, {
        onToken: (fragment) => {
          raw += fragment;
          patchAssistant({ text: raw });
        },
        onFinal: (finalText) => patchAssistant({ text: finalText, streaming: false }),
        onDone: () => {
          patchAssistant({ streaming: false });
          fetchThread()
            .then(setMessages)
            .catch(() => {});
        },
        onError: (message) => patchAssistant({ text: `Couldn't write the brief — ${message}`, streaming: false }),
      });
    } catch (err) {
      const detail = err instanceof Error ? err.message : "Something went wrong reaching Brain.";
      patchAssistant({ text: `Couldn't write the brief — ${detail}`, streaming: false });
    } finally {
      setIsTyping(false);
    }
  }

  return (
    <div className="brain-shell brain-ask">
      <header className="topbar">
        <span className="wordmark">Brain</span>
        {open && <StatsBar />}
        {activeOrgId && (
          <button
            className="icon-btn"
            onClick={brief}
            disabled={isTyping}
            title="Daily brief from the active company"
            aria-label="Daily brief"
          >
            <Sunrise size={14} strokeWidth={2} />
          </button>
        )}
        <button
          className="icon-btn"
          onClick={() => openBuilder()}
          title="Build a company with Brain"
          aria-label="Build a company"
        >
          <Building2 size={14} strokeWidth={2} />
        </button>
        <button
          className="icon-btn"
          onClick={() => setDrawer((d) => (d === "settings" ? null : "settings"))}
          title="Brain settings (models)"
          aria-label="Settings"
          aria-pressed={drawer === "settings"}
        >
          <Settings size={14} strokeWidth={2} />
        </button>
        {hasMessages && (
          <button className="icon-btn" onClick={reset} title="Start a new conversation">
            <RotateCcw size={14} strokeWidth={2} />
          </button>
        )}
        <button className="icon-btn" onClick={onClose} title="Close (Esc)" aria-label="Close">
          <X size={14} strokeWidth={2} />
        </button>
      </header>

      {!ready ? null : !hasMessages ? (
        <div className="hero">
          <Mascot state={brainState} size={120} />
          <h1>What can Brain do for you today?</h1>
          <p>One conversation, no history to dig through — just start typing.</p>
          <div className="hero-prompts">
            <button className="hero-chip" onClick={() => openBuilder()}>
              Set up a company with Brain
            </button>
            {activeOrgId && (
              <button className="hero-chip" onClick={brief}>
                Daily brief from the active company
              </button>
            )}
            {prompts.map((p) => (
              <button key={p} className="hero-chip" onClick={() => send(p)}>
                {p}
              </button>
            ))}
          </div>
        </div>
      ) : (
        <div className="chat-scroll" ref={scrollRef}>
          <div className="chat-thread">
            <div className="thread-mascot">
              <Mascot state={brainState} size={64} />
            </div>
            {messages.map((m) => (
              <MessageBubble key={m.id} message={m} />
            ))}
          </div>
        </div>
      )}

      {drawer === "settings" && <SettingsPanel onClose={() => setDrawer(null)} />}
      {builder && (
        <CompanyBuilder
          initialBrief={builderBrief ?? undefined}
          onClose={() => {
            setBuilder(false);
            setBuilderBrief(null);
          }}
        />
      )}

      <Composer
        value={draft}
        onChange={setDraft}
        onSend={() => send()}
        disabled={isTyping}
        listening={listening}
        onToggleListening={toggleListening}
        voice={voice}
        focusWhen={open && !builder && drawer === null}
      />
    </div>
  );
}

export default BrainPanel;

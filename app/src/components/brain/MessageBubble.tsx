import type { Message } from "../../types/brain";

const THINK_OPEN = "<think>";
const THINK_CLOSE = "</think>";

/**
 * A streaming assistant message's `text` is raw model output, which may
 * contain an in-progress or finished `<think>...</think>` block ahead of
 * the real answer (see `brain-api.ts`'s `streamMessage` doc). Historical
 * messages loaded from `rust_brain_messages` never have one - the server
 * only ever persists the already-stripped final reply - so `thinking`
 * comes back `null` for those and this is a no-op passthrough.
 */
function splitThinking(raw: string): { thinking: string | null; thinkingDone: boolean; answer: string } {
  const start = raw.indexOf(THINK_OPEN);
  if (start === -1) return { thinking: null, thinkingDone: false, answer: raw };

  const afterOpen = raw.slice(start + THINK_OPEN.length);
  const end = afterOpen.indexOf(THINK_CLOSE);
  if (end === -1) return { thinking: afterOpen, thinkingDone: false, answer: "" };

  return { thinking: afterOpen.slice(0, end), thinkingDone: true, answer: afterOpen.slice(end + THINK_CLOSE.length).trimStart() };
}

export default function MessageBubble({ message }: { message: Message }) {
  if (message.role === "user") {
    return (
      <div className="msg-row msg-row-user">
        <div className="msg-bubble">
          <p>{message.text}</p>
        </div>
        <span className="msg-time">{message.time}</span>
      </div>
    );
  }

  const { thinking, thinkingDone, answer } = splitThinking(message.text);
  const waitingForFirstToken = message.streaming && !thinking && !answer;

  return (
    <div className="msg-row msg-row-assistant">
      <span className="msg-dot" aria-hidden />
      <div className="msg-body">
        {thinking !== null && (
          <details className="msg-thinking" open={!thinkingDone}>
            <summary>{thinkingDone ? "Thought for a bit" : "Thinking…"}</summary>
            <p className="msg-thinking-text">{thinking}</p>
          </details>
        )}
        {waitingForFirstToken ? (
          <TypingDots />
        ) : (
          (answer || !message.streaming) && (
            <p>
              {answer}
              {message.streaming && <span className="msg-cursor" aria-hidden />}
            </p>
          )
        )}
        <span className="msg-time">{message.time}</span>
      </div>
    </div>
  );
}

function TypingDots() {
  return (
    <div className="typing-dots">
      <span />
      <span />
      <span />
    </div>
  );
}

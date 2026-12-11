// Talk to an agent (the experimental Speko voice path, done locally): in a
// conversation, Talk records from the mic,
// the voice sidecar transcribes it on this Mac (`transcribeAudio`, Moonshine),
// and the words go to the agent like a typed message. While Talk is on, each
// new reply from the agent is read aloud with the system voice; Mute stops
// that. The conversation itself is the call's transcript. Nothing is sent to
// a voice provider.

import { useEffect, useRef, useState } from 'react';
import { Loader2, Mic, MicOff, Square, Volume2, VolumeX } from 'lucide-react';
import { VoiceRecorder } from '../../lib/brain-voice';
import { transcribeAudio } from '../../lib/brain-api';
import { prepareVoice } from '../../lib/voice';
import { useToastStore } from '../../stores/toast-store';
import { Button } from './ui';

/** What's read aloud: Markdown marks and code blocks out, so it sounds like speech. */
function speakable(text: string): string {
  return text
    .replace(/```[\s\S]*?```/g, ' (code) ')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/[*_#>]+/g, '')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .trim();
}

/**
 * The Talk control for one conversation. `lastReply` is the newest agent
 * message (id and text); `onSend` sends what was said and resolves once Rust has it.
 */
export function TalkControl({ lastReply, onSend, onError }: { lastReply: { id: string; body: string } | null; onSend: (text: string) => Promise<void>; onError: (message: string | null) => void }) {
  const [on, setOn] = useState(false);
  const [state, setState] = useState<'idle' | 'listening' | 'transcribing'>('idle');
  const [muted, setMuted] = useState(false);
  const recorder = useRef<VoiceRecorder | null>(null);
  // Replies at or before this one were there before Talk started: not read out.
  const heard = useRef<string | null>(null);

  useEffect(() => {
    if (!on || muted || !lastReply || lastReply.id === heard.current || !('speechSynthesis' in window)) return;
    heard.current = lastReply.id;
    window.speechSynthesis.cancel();
    window.speechSynthesis.speak(new SpeechSynthesisUtterance(speakable(lastReply.body)));
  }, [on, muted, lastReply]);

  useEffect(() => () => window.speechSynthesis?.cancel(), []);

  const toggleTalk = () => {
    if (on) {
      window.speechSynthesis?.cancel();
      recorder.current = null;
      setState('idle');
      setOn(false);
      return;
    }
    heard.current = lastReply?.id ?? null;
    setOn(true);
  };

  const record = async () => {
    onError(null);
    if (state === 'listening') {
      const r = recorder.current;
      recorder.current = null;
      if (!r) return;
      setState('transcribing');
      try {
        const text = (await transcribeAudio(await r.stop())).trim();
        if (text) await onSend(text);
      } catch (e) {
        onError(e instanceof Error ? e.message : String(e));
      } finally {
        setState('idle');
      }
      return;
    }
    try {
      window.speechSynthesis?.cancel();
      // First use downloads the ~250 MB model: a toast says it started and
      // another when it's in; the spinner shows meanwhile.
      setState('transcribing');
      await prepareVoice(() =>
        useToastStore.getState().show({
          kind: 'info',
          title: 'Downloading the voice model',
          body: 'About 240 MB, one time. Progress is in Brain → Settings → Voice.',
        }),
      );
    } catch (e) {
      setState('idle');
      onError(`Couldn't start voice: ${e instanceof Error ? e.message : String(e)}`);
      return;
    }
    try {
      const r = new VoiceRecorder();
      await r.start();
      recorder.current = r;
      setState('listening');
    } catch (e) {
      setState('idle');
      onError(`Couldn't start the microphone: ${e instanceof Error ? e.message : String(e)}. Allow it in System Settings → Privacy & Security → Microphone.`);
    }
  };

  if (!on) {
    return (
      <Button kind="ghost" onClick={toggleTalk} title="Talk to the agent: speak, and hear its replies">
        <Mic size={12} /> Talk
      </Button>
    );
  }
  return (
    <span className="inline-flex items-center gap-1">
      <Button kind={state === 'listening' ? 'primary' : 'secondary'} disabled={state === 'transcribing'} onClick={() => void record()} title={state === 'listening' ? 'Stop and send what you said' : 'Start speaking'}>
        {state === 'transcribing' ? <Loader2 size={12} className="animate-spin" /> : state === 'listening' ? <Square size={12} /> : <Mic size={12} />}
        {state === 'listening' ? 'Send' : state === 'transcribing' ? 'Hearing…' : 'Speak'}
      </Button>
      <button aria-label={muted ? 'Read replies aloud' : 'Mute replies'} title={muted ? 'Read replies aloud' : 'Mute replies'} onClick={() => { window.speechSynthesis?.cancel(); setMuted((m) => !m); }} className="p-1.5 rounded-md text-muted-foreground hover:bg-surface-hover">
        {muted ? <VolumeX size={13} /> : <Volume2 size={13} />}
      </button>
      <button aria-label="End talk" title="End talk" onClick={toggleTalk} className="p-1.5 rounded-md text-muted-foreground hover:bg-surface-hover">
        <MicOff size={13} />
      </button>
    </span>
  );
}

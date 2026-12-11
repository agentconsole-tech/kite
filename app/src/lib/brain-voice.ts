// Mic capture for the composer's voice input. Records via MediaRecorder,
// then resamples/downmixes to the 16kHz mono f32 PCM the `/api/transcribe`
// endpoint expects — that reshaping happens here in the browser so the
// server (and the `stt` crate underneath it) never has to decode an audio
// container or codec, just reinterpret raw floats.

export class VoiceRecorder {
  private stream: MediaStream | null = null;
  private recorder: MediaRecorder | null = null;
  private chunks: Blob[] = [];

  async start(): Promise<void> {
    this.stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    this.chunks = [];
    this.recorder = new MediaRecorder(this.stream);
    this.recorder.ondataavailable = (e) => {
      if (e.data.size > 0) this.chunks.push(e.data);
    };
    this.recorder.start();
  }

  /** Stops recording and returns 16kHz mono f32 PCM samples. */
  async stop(): Promise<Float32Array> {
    const recorder = this.recorder;
    if (!recorder) throw new Error("recording was never started");

    const blob = await new Promise<Blob>((resolve) => {
      recorder.addEventListener(
        "stop",
        () => resolve(new Blob(this.chunks, { type: recorder.mimeType })),
        { once: true },
      );
      recorder.stop();
    });

    this.stream?.getTracks().forEach((t) => t.stop());
    this.stream = null;
    this.recorder = null;

    return resample16kMono(await blob.arrayBuffer());
  }
}

async function resample16kMono(arrayBuffer: ArrayBuffer): Promise<Float32Array> {
  const TARGET_RATE = 16000;
  const audioCtx = new AudioContext();
  let decoded: AudioBuffer;
  try {
    decoded = await audioCtx.decodeAudioData(arrayBuffer);
  } finally {
    await audioCtx.close();
  }

  // A mono destination makes the offline render downmix channels for us;
  // the sample-rate change alone is what does the resampling.
  const offline = new OfflineAudioContext(1, Math.ceil(decoded.duration * TARGET_RATE), TARGET_RATE);
  const source = offline.createBufferSource();
  source.buffer = decoded;
  source.connect(offline.destination);
  source.start();

  const rendered = await offline.startRendering();
  return rendered.getChannelData(0);
}

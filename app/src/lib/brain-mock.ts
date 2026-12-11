const fallbackReplies = [
  "That tracks. Tell me more about the constraint you're optimizing for and I'll narrow it down.",
  "A few directions come to mind — want the quick take or the version with tradeoffs spelled out?",
  "Noted. If you have a specific example in front of you, sharing it will get you a sharper answer than the general case.",
  "Fair point — I was assuming the common case. What makes yours different?",
];

export function mockReply(userText: string): string {
  const lower = userText.toLowerCase();
  if (lower.includes("?") && lower.length < 60) {
    return "Short answer: it depends on scale. Under a few thousand records, don't bother optimizing this — reach for it again once it's actually the bottleneck.";
  }
  if (lower.includes("thank")) {
    return "Anytime — I'm right here if anything else comes up.";
  }
  return fallbackReplies[Math.floor(Math.random() * fallbackReplies.length)];
}

export function nowTime(): string {
  return new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

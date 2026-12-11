import { useEffect, useState } from "react";
import { Cpu, MemoryStick } from "lucide-react";
import { fetchStats, type Stats } from "../../lib/brain-api";

const POLL_MS = 2000;

function formatMb(mb: number): string {
  return mb >= 1024 ? `${(mb / 1024).toFixed(1)}GB` : `${Math.round(mb)}MB`;
}

export default function StatsBar() {
  const [stats, setStats] = useState<Stats | null>(null);

  useEffect(() => {
    let cancelled = false;
    function poll() {
      fetchStats()
        .then((s) => {
          if (!cancelled) setStats(s);
        })
        .catch(() => {
          if (!cancelled) setStats(null);
        });
    }
    poll();
    const id = setInterval(poll, POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, []);

  if (!stats) return null;

  return (
    <div className="stats-bar" title="Kite (Brain) resource usage; stt = voice sidecar">
      <span className="stats-item">
        <Cpu size={12} strokeWidth={2} />
        {stats.cpu_percent.toFixed(0)}%
      </span>
      <span className="stats-item">
        <MemoryStick size={12} strokeWidth={2} />
        {formatMb(stats.memory_mb)}
      </span>
      <span className="stats-sep" />
      <span className={"stats-model" + (stats.stt.loaded ? " stats-model-on" : "")}>
        stt {formatMb(stats.stt.size_mb)}
      </span>
      <span className={"stats-model" + (stats.llm.loaded ? " stats-model-on" : "")}>
        agent
      </span>
    </div>
  );
}

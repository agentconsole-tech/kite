// Task panel → Services: start a dev server or
// other long-running command in the task's worktree, open the URL it prints,
// read its output and stop it. Rust runs it under Kite's process supervisor
// and watches it (`rust_org_start_service`, `rust_org_stop_service`, `rust_org_service_logs`).

import { useEffect, useState } from 'react';
import { ExternalLink, Play, Square } from 'lucide-react';
import { cn } from '../../lib/cn';
import { useOrgData } from '../../hooks/use-org-data';
import { orgErrorMessage, serviceLogs, startService, stopService, taskServices } from '../../lib/org-api';
import { ago, Button, Card, ErrorNote, inputFull } from './ui';

function Logs({ id }: { id: string }) {
  const [lines, setLines] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    const load = () => serviceLogs(id).then((l) => live && setLines(l)).catch(() => {});
    load();
    const t = setInterval(load, 2000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [id]);
  return <pre className="max-h-48 overflow-auto rounded bg-muted/40 p-2 text-[11px] text-foreground whitespace-pre-wrap">{lines.slice(-80).join('\n') || 'No output yet.'}</pre>;
}

/** Services for one task (shown once it has a worktree). */
export function ServicesCard({ taskId, hasWorktree }: { taskId: string; hasWorktree: boolean }) {
  const services = useOrgData(() => taskServices(taskId), [taskId]);
  const [name, setName] = useState('web');
  const [command, setCommand] = useState('npm run dev');
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!hasWorktree) return null;
  const run = (p: Promise<unknown>) =>
    p
      .then(() => {
        setError(null);
        services.reload();
      })
      .catch((e) => setError(orgErrorMessage(e)));
  const openUrl = async (url: string) => {
    const { openUrl: open } = await import('@tauri-apps/plugin-opener');
    await open(url);
  };
  return (
    <Card title="Services">
      <div className="space-y-2 text-[12px]">
        <div className="flex gap-2">
          <input className={cn(inputFull, 'w-24')} value={name} onChange={(e) => setName(e.target.value)} aria-label="Service name" />
          <input className={cn(inputFull, 'flex-1 font-mono')} value={command} onChange={(e) => setCommand(e.target.value)} aria-label="Command" />
          <Button kind="secondary" disabled={!name.trim() || !command.trim()} onClick={() => run(startService(taskId, name, command))}>
            <Play size={12} /> Start
          </Button>
        </div>
        {(services.data ?? []).map((s) => (
          <div key={s.id} className="space-y-1">
            <div className="flex items-center gap-2">
              <button className="flex-1 text-left" onClick={() => setOpen(open === s.id ? null : s.id)} aria-expanded={open === s.id}>
                <span className="text-foreground">{s.name}</span> <span className="font-mono text-muted-foreground">{s.command}</span>
              </button>
              <span className={cn('text-[11px]', s.status === 'running' ? 'text-success' : s.status === 'failed' ? 'text-error' : 'text-muted-foreground')}>{s.status === 'running' ? `running ${ago(s.startedAt)}` : s.exitDetail ?? s.status}</span>
              {s.url && (
                <button className="p-1 text-accent" aria-label={`Open ${s.url}`} title={s.url} onClick={() => openUrl(s.url!)}>
                  <ExternalLink size={12} />
                </button>
              )}
              {s.status === 'running' && (
                <button className="p-1 text-muted-foreground hover:text-error" aria-label={`Stop ${s.name}`} onClick={() => run(stopService(s.id))}>
                  <Square size={12} />
                </button>
              )}
            </div>
            {open === s.id && <Logs id={s.id} />}
          </div>
        ))}
        <ErrorNote message={error} />
      </div>
    </Card>
  );
}

// One headline number on the Dashboard. A tile with `onClick` is a button; without
// one it's a figure (a dashboard shouldn't look clickable when it isn't).

import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

export function Tile({
  label,
  value,
  sub,
  onClick,
  accent,
}: {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  onClick?: () => void;
  /** Draw the number in accent and the border brighter (something needs you). */
  accent?: boolean;
}) {
  const body = (
    <>
      <p className="text-[11px] font-medium uppercase tracking-wider text-muted-foreground">{label}</p>
      <p className={cn('mt-0.5 text-[22px] font-semibold tabular-nums leading-tight', accent ? 'text-accent' : 'text-foreground')}>
        {value}
      </p>
      {sub && <p className="mt-0.5 truncate text-[11px] text-muted-foreground">{sub}</p>}
    </>
  );
  const className = cn(
    'rounded-xl border bg-surface/50 px-4 py-3 text-left transition-colors',
    accent ? 'border-accent/40' : 'border-border',
    onClick && 'hover:border-border-bright hover:bg-surface-hover',
  );
  return onClick ? (
    <button type="button" onClick={onClick} className={className}>
      {body}
    </button>
  ) : (
    <div className={className}>{body}</div>
  );
}

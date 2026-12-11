import { useState } from 'react';
import { CircleAlert, TriangleAlert } from 'lucide-react';
import { cn } from '../../lib/cn';

// Small, dependency-free chart primitives for the Dashboard, built to the
// dataviz mark specs: one series → one hue (Kite's accent), bars ≤ 24px
// with a 4px rounded data-end and square base, 2px gaps, solid hairline
// grid, compact ticks, text in text tokens (never the series color), a
// per-mark hover/focus tooltip (value first), and every value reachable
// without hovering (focusable marks with aria labels + a table view).

/** 1,284 → "1.3K", 4_200_000 → "4.2M". */
export function compact(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 10_000 ? 0 : 1)}K`;
  return String(Math.round(n));
}

/** Clean axis maximum: 1/2/5 × 10^k at or above `max`. */
function niceMax(max: number): number {
  if (max <= 0) return 1;
  const pow = 10 ** Math.floor(Math.log10(max));
  const step = [1, 2, 5, 10].find((m) => m * pow >= max) ?? 10;
  return step * pow;
}

export interface ColumnPoint {
  key: string;
  /** X-axis label (shown sparsely). */
  label: string;
  value: number;
  /** Secondary tooltip line, e.g. "Mon 24 Oct". */
  detail: string;
}

export function ColumnChart({
  points,
  valueLabel,
  height = 140,
  labelEvery = 1,
  emphasizeIndex,
}: {
  points: ColumnPoint[];
  /** Unit for tooltips and the table ("tokens", "turns"). */
  valueLabel: string;
  height?: number;
  /** Show every Nth x label (the tooltip/table carry the rest). */
  labelEvery?: number;
  /** Optional bar drawn at full accent while others are slightly muted (emphasis). */
  emphasizeIndex?: number | null;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const [asTable, setAsTable] = useState(false);
  const top = niceMax(Math.max(0, ...points.map((p) => p.value)));

  if (asTable) {
    return (
      <div>
        <div className="max-h-56 overflow-auto rounded-md border border-border">
          <table className="w-full text-[11px]">
            <tbody>
              {points.map((p) => (
                <tr key={p.key} className="border-b border-border last:border-0">
                  <td className="px-2 py-1 text-muted-foreground">{p.detail}</td>
                  <td className="px-2 py-1 text-right tabular-nums text-foreground">
                    {p.value.toLocaleString()} {valueLabel}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <button onClick={() => setAsTable(false)} className="mt-1 text-[11px] text-muted-foreground hover:text-foreground">
          Show chart
        </button>
      </div>
    );
  }

  return (
    <div>
      <div className="flex gap-2">
        {/* Y ticks: 0, half, top. */}
        <div className="flex w-8 shrink-0 flex-col justify-between text-right text-[10px] tabular-nums text-muted-foreground/70" style={{ height }}>
          <span>{compact(top)}</span>
          <span>{compact(top / 2)}</span>
          <span>0</span>
        </div>
        <div className="relative min-w-0 flex-1" style={{ height }}>
          {/* Solid hairline grid, recessive. */}
          {[0, 0.5, 1].map((f) => (
            <div key={f} className="absolute inset-x-0 border-t border-border/70" style={{ top: `${f * 100}%` }} />
          ))}
          <div className="absolute inset-0 flex items-end gap-[2px]">
            {points.map((p, i) => {
              const pct = (p.value / top) * 100;
              const active = hover === i;
              const muted = emphasizeIndex != null && emphasizeIndex !== i;
              return (
                <button
                  key={p.key}
                  aria-label={`${p.detail}: ${p.value.toLocaleString()} ${valueLabel}`}
                  onPointerEnter={() => setHover(i)}
                  onPointerLeave={() => setHover(null)}
                  onFocus={() => setHover(i)}
                  onBlur={() => setHover(null)}
                  // The hit target is the whole column slot, not just the bar.
                  className="relative flex h-full min-w-0 flex-1 items-end justify-center outline-none"
                >
                  <span
                    className={cn(
                      'block w-full max-w-6 rounded-t-[4px] transition-opacity',
                      p.value > 0 ? 'bg-accent' : 'bg-transparent',
                      muted && !active && 'opacity-45',
                      active && 'opacity-80',
                    )}
                    style={{ height: p.value > 0 ? `max(${pct}%, 2px)` : 0 }}
                  />
                  {active && (
                    <span className="pointer-events-none absolute bottom-full z-10 mb-1 whitespace-nowrap rounded-md border border-border bg-surface px-2 py-1 text-left shadow-lg">
                      <span className="block text-[11px] font-semibold text-foreground">
                        {p.value.toLocaleString()} {valueLabel}
                      </span>
                      <span className="block text-[11px] text-muted-foreground">{p.detail}</span>
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        </div>
      </div>
      <div className="ml-10 mt-1 flex gap-[2px]">
        {points.map((p, i) => (
          <span key={p.key} className="min-w-0 flex-1 truncate text-center text-[10px] text-muted-foreground/70">
            {i % labelEvery === 0 ? p.label : ''}
          </span>
        ))}
      </div>
      <button onClick={() => setAsTable(true)} className="ml-10 mt-1 text-[11px] text-muted-foreground hover:text-foreground">
        Show table
      </button>
    </div>
  );
}

export interface BarItem {
  name: string;
  value: number;
  /** Shown after the value, e.g. "12 turns". */
  note?: string;
}

/** Horizontal bars for a ranked list; value at the tip, one hue. */
export function HBars({ items, max = 6, valueLabel }: { items: BarItem[]; max?: number; valueLabel: string }) {
  const shown = items.slice(0, max);
  const hidden = items.length - shown.length;
  const top = Math.max(1, ...shown.map((i) => i.value));
  if (shown.length === 0) return <p className="text-[11px] text-muted-foreground">No activity in this period.</p>;
  return (
    <div className="space-y-2">
      {shown.map((item) => (
        <div key={item.name} className="text-[11px]" aria-label={`${item.name}: ${item.value.toLocaleString()} ${valueLabel}`}>
          <div className="mb-0.5 flex items-baseline justify-between gap-2">
            <span className="truncate text-foreground">{item.name}</span>
            <span className="shrink-0 tabular-nums text-muted-foreground">
              {compact(item.value)} {valueLabel}
              {item.note ? ` · ${item.note}` : ''}
            </span>
          </div>
          <div className="h-1.5 rounded-full">
            <div className="h-full rounded-full bg-accent" style={{ width: `${Math.max(2, (item.value / top) * 100)}%` }} />
          </div>
        </div>
      ))}
      {hidden > 0 && <p className="text-[11px] text-muted-foreground">+{hidden} more</p>}
    </div>
  );
}

/**
 * Quota meter. Severity uses Kite's status tokens (success → warning →
 * error) and is never color-alone: the % is always printed, and ≥80% adds
 * an icon + "Near limit" / "At limit" (validated: light-mode amber vs red
 * fall just under the normal-vision floor, so the label is required).
 */
export function Meter({ value, label, trailing }: { value: number; label: string; trailing?: string }) {
  const pct = Math.round(value * 100);
  const level = value >= 0.95 ? 'error' : value >= 0.8 ? 'warning' : 'success';
  const fill = { success: 'bg-success', warning: 'bg-warning', error: 'bg-error' }[level];
  const track = { success: 'bg-success/15', warning: 'bg-warning/15', error: 'bg-error/15' }[level];
  return (
    <div className="flex items-center gap-3 text-[11px]">
      <span className="w-16 shrink-0 text-muted-foreground">{label}</span>
      <div
        role="meter"
        aria-label={`${label} limit used`}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={pct}
        className={cn('h-1.5 flex-1 rounded-full', track)}
      >
        <div className={cn('h-full rounded-full', fill)} style={{ width: `${Math.min(100, Math.max(pct, 1))}%` }} />
      </div>
      <span className="flex w-28 shrink-0 items-center gap-1 tabular-nums text-foreground">
        {level === 'error' && <CircleAlert size={11} className="text-error" aria-hidden />}
        {level === 'warning' && <TriangleAlert size={11} className="text-warning" aria-hidden />}
        {pct}%{level === 'error' ? ' · At limit' : level === 'warning' ? ' · Near limit' : ''}
      </span>
      {trailing && <span className="w-24 shrink-0 text-right text-muted-foreground">{trailing}</span>}
    </div>
  );
}

/** Small context-window bar for the agents table (single hue). */
export function ContextBar({ value }: { value: number | null }) {
  if (value == null) return <span className="text-[11px] text-muted-foreground/60">—</span>;
  const pct = Math.round(value * 100);
  return (
    <span className="flex items-center gap-2" aria-label={`${pct}% of context used`}>
      <span className="h-1 w-20 rounded-full bg-accent/15">
        <span className="block h-full rounded-full bg-accent" style={{ width: `${Math.max(pct, 2)}%` }} />
      </span>
      <span className="w-8 text-right text-[11px] tabular-nums text-muted-foreground">{pct}%</span>
    </span>
  );
}

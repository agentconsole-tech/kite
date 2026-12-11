// Composer drafts (`steering/drafts`): kept per key in the webview's
// localStorage, so they survive switching tasks, reloads and restarts.
// Drafts are per device; a draft is cleared only after the
// send succeeds, so an uncertain submission never loses the text.

import { useCallback, useState } from 'react';

const PREFIX = 'kite.org.draft.';

function read<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(PREFIX + key);
    return raw === null ? fallback : (JSON.parse(raw) as T);
  } catch {
    return fallback;
  }
}

function write<T>(key: string, value: T | null) {
  try {
    if (value === null) localStorage.removeItem(PREFIX + key);
    else localStorage.setItem(PREFIX + key, JSON.stringify(value));
  } catch {
    // Storage unavailable: the draft lives only in memory.
  }
}

/** `[value, set, clear]`. Re-mount (key the component) when `key` changes. */
export function useDraft<T>(key: string, empty: T): [T, (next: T | ((prev: T) => T)) => void, () => void] {
  const [value, setValue] = useState<T>(() => read(key, empty));
  const set = useCallback(
    (next: T | ((prev: T) => T)) =>
      setValue((prev) => {
        const v = typeof next === 'function' ? (next as (p: T) => T)(prev) : next;
        write(key, v);
        return v;
      }),
    [key],
  );
  const clear = useCallback(() => {
    write(key, null);
    setValue(empty);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  return [value, set, clear];
}

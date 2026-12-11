// Data hook for the Company screens: every org read goes through Rust and
// refreshes on `org:changed`, and again when the window comes back into focus
// (recovery and reconnect: events missed while asleep or hidden don't
// leave a screen stale), so screens never cache org data themselves.

import { useCallback, useEffect, useRef, useState } from 'react';
import { onOrgChanged, orgErrorMessage } from '../lib/org-api';

/**
 * Read org data from Rust and keep it fresh: refetches when `deps` change and
 * whenever the engine emits `org:changed` or the window regains focus
 * (coalesced, so a burst of events means one read). Keeps showing the last good data while refetching.
 */
export function useOrgData<T>(fetch: () => Promise<T>, deps: unknown[]): { data: T | null; error: string | null; reload: () => void } {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const fetchRef = useRef(fetch);
  fetchRef.current = fetch;
  const seq = useRef(0);

  const reload = useCallback(() => {
    const mine = ++seq.current;
    fetchRef
      .current()
      .then((d) => {
        if (mine === seq.current) {
          setData(d);
          setError(null);
        }
      })
      .catch((e) => {
        if (mine === seq.current) setError(orgErrorMessage(e));
      });
  }, []);

  useEffect(() => {
    setData(null);
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const soon = () => {
      if (timer) clearTimeout(timer);
      timer = setTimeout(reload, 120);
    };
    const un = onOrgChanged(soon);
    const onVisible = () => document.visibilityState === 'visible' && soon();
    window.addEventListener('focus', soon);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      if (timer) clearTimeout(timer);
      window.removeEventListener('focus', soon);
      document.removeEventListener('visibilitychange', onVisible);
      un.then((f) => f());
    };
  }, [reload]);

  return { data, error, reload };
}

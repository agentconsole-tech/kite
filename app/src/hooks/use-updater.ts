import { useEffect, useState } from "react";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

export function useUpdater() {
  const [updateAvailable, setUpdateAvailable] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [version, setVersion] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;

    const checkForUpdate = async () => {
      try {
        const update = await check();
        if (update && !cancelled) {
          setUpdateAvailable(true);
          setVersion(update.version);
        }
      } catch {
        // Silently fail — no update server or offline
      }
    };

    checkForUpdate();

    // Check every 30 minutes
    const interval = setInterval(checkForUpdate, 30 * 60 * 1000);
    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, []);

  const installUpdate = async () => {
    try {
      setUpdating(true);
      const update = await check();
      if (update) {
        await update.downloadAndInstall();
        await relaunch();
      }
    } catch {
      setUpdating(false);
    }
  };

  return { updateAvailable, updating, version, installUpdate };
}

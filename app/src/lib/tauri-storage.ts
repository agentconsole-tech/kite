import { readTextFile, writeTextFile, mkdir, exists } from '@tauri-apps/plugin-fs';
import { appDataDir } from '@tauri-apps/api/path';
import type { StateStorage } from 'zustand/middleware';

let basePath: string | null = null;

async function getBasePath(): Promise<string> {
  if (basePath) return basePath;
  basePath = await appDataDir();
  const dirExists = await exists(basePath);
  if (!dirExists) {
    await mkdir(basePath, { recursive: true });
  }
  return basePath;
}

function filePath(name: string): Promise<string> {
  return getBasePath().then((dir) => `${dir}${name}.json`);
}

/**
 * Zustand persist storage backed by filesystem.
 * No 5MB limit — stores as JSON files in Tauri appDataDir.
 * Use: persist(..., { storage: tauriStorage })
 */
export const tauriStorage: StateStorage = {
  getItem: async (name) => {
    try {
      const path = await filePath(name);
      const fileExists = await exists(path);
      if (!fileExists) return null;
      return await readTextFile(path);
    } catch {
      return null;
    }
  },
  setItem: async (name, value) => {
    try {
      const path = await filePath(name);
      await writeTextFile(path, value);
    } catch {
      // Silently fail — don't crash the app
    }
  },
  removeItem: async (name) => {
    try {
      const { remove } = await import('@tauri-apps/plugin-fs');
      const path = await filePath(name);
      await remove(path);
    } catch {
      // File may not exist
    }
  },
};

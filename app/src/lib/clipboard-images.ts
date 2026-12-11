// Screenshots pasted from the clipboard, turned into task attachments. The
// browser only exposes clipboard images on a paste event; these helpers pull the
// image files out of the payload, give each a readable name, base64-encode it
// (compact over IPC) and send it to Rust, which stores and records it.

import { attachImageData } from './org-api';
import type { Attachment } from '../types/org';

const IMAGE_EXTENSIONS: Record<string, string> = {
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/gif': 'gif',
  'image/webp': 'webp',
  'image/svg+xml': 'svg',
  'image/tiff': 'tiff',
  'image/bmp': 'bmp',
  'image/heic': 'heic',
};

function pad(n: number): string {
  return String(n).padStart(2, '0');
}

/** The image files carried by a paste event, in clipboard order. */
export function imagesFromClipboard(data: DataTransfer | null): File[] {
  if (!data) return [];
  const images: File[] = [];
  for (const item of Array.from(data.items)) {
    if (item.kind !== 'file') continue;
    const file = item.getAsFile();
    if (file && file.type.startsWith('image/')) images.push(file);
  }
  // Some webviews expose clipboard images only through `files`.
  if (images.length === 0) {
    for (const file of Array.from(data.files)) {
      if (file.type.startsWith('image/')) images.push(file);
    }
  }
  return images;
}

/** A readable, collision-resistant name for a pasted image (e.g. `Screenshot 2026-11-12 at 01.23.45.png`). */
export function pastedImageName(file: File, index = 0): string {
  const fromName = file.name.includes('.') ? file.name.split('.').pop()!.toLowerCase() : '';
  const ext = IMAGE_EXTENSIONS[file.type.toLowerCase()] ?? (/^[a-z0-9]{1,8}$/.test(fromName) ? fromName : 'png');
  const d = new Date();
  const day = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const time = `${pad(d.getHours())}.${pad(d.getMinutes())}.${pad(d.getSeconds())}`;
  return `Screenshot ${day} at ${time}${index > 0 ? ` (${index + 1})` : ''}.${ext}`;
}

/** A blob as base64 (without the data-URL prefix), for the Rust command. */
function readBase64(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error('Could not read the pasted image'));
    reader.onload = () => {
      const result = typeof reader.result === 'string' ? reader.result : '';
      const comma = result.indexOf(',');
      if (comma < 0) reject(new Error('Could not read the pasted image'));
      else resolve(result.slice(comma + 1));
    };
    reader.readAsDataURL(file);
  });
}

/**
 * Attach pasted images to a task, one at a time (so one large screenshot
 * doesn't crowd out the next). Resolves with what Rust stored; throws on the
 * first failure, naming the image.
 */
export async function attachPastedImages(taskId: string, files: File[]): Promise<Attachment[]> {
  const made: Attachment[] = [];
  for (let i = 0; i < files.length; i++) {
    const name = pastedImageName(files[i], i);
    try {
      made.push(await attachImageData(taskId, name, await readBase64(files[i])));
    } catch (e) {
      throw new Error(`${name}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  return made;
}

// Window-wide paste capture for screens. While mounted and enabled, an image
// pasted anywhere (the composer, a field or the page) is handed to `onImages`;
// text pastes are untouched. A focused editor that handles its own image paste
// can call `stopPropagation`, since this listener runs on `window`.

import { useEffect, useRef } from 'react';
import { imagesFromClipboard } from '../lib/clipboard-images';

/**
 * Call `onImages` with any image files on a paste, and swallow the default
 * insert. Keeps the latest callback without re-registering the listener.
 */
export function usePasteImages(onImages: (files: File[]) => void, enabled = true): void {
  const callback = useRef(onImages);
  callback.current = onImages;
  useEffect(() => {
    if (!enabled) return;
    const onPaste = (e: ClipboardEvent) => {
      const files = imagesFromClipboard(e.clipboardData);
      if (files.length === 0) return;
      e.preventDefault();
      callback.current(files);
    };
    window.addEventListener('paste', onPaste);
    return () => window.removeEventListener('paste', onPaste);
  }, [enabled]);
}

// The app's top-level screens. `org` is the company (its sections live in the
// org UI store); the rest are app-level areas. The API client and the Canvas
// were removed on 2026-12-11, and Settings is now its own screen.

/** Which top-level screen the main area shows. */
export type ActiveMode = 'dashboard' | 'office' | 'org' | 'settings';

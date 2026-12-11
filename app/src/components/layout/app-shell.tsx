import { StatusBar } from './status-bar';
import { DownloadTopBar } from './download-topbar';

// One shell for the whole app: the company-led sidebar and main area come from
// `children` (views/workspace-view.tsx). There is no icon rail and no
// full-page mode that swaps the chrome.

/** The app frame: download bar on top, the main area, the status bar below. */
export function AppShell({ children }: { children: React.ReactNode }) {
  return (
    <div className="flex h-screen w-screen overflow-hidden bg-background">
      <div className="flex flex-col flex-1 min-w-0">
        <DownloadTopBar />
        <main className="flex-1 overflow-hidden min-h-0">{children}</main>
        <StatusBar />
      </div>
    </div>
  );
}

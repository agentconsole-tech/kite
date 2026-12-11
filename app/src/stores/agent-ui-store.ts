import { create } from 'zustand';

// Which agent chat the read-only ChatViewer shows (components/agents/
// chat-viewer.tsx). The Dashboard, ⌘K and toasts open chats
// through here; the Agents page that used to host them was removed.
interface AgentUiState {
  /** The chat open in ChatViewer, or null. */
  viewChatId: string | null;
  /** Show `chatId` in the viewer, over whatever page is open. */
  openChat: (chatId: string) => void;
  closeChat: () => void;
}

export const useAgentUiStore = create<AgentUiState>((set) => ({
  viewChatId: null,
  openChat: (chatId) => set({ viewChatId: chatId }),
  closeChat: () => set({ viewChatId: null }),
}));

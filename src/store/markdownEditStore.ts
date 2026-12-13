// src/store/markdownEditStore.ts
import { create } from "zustand";

interface MarkdownEditState {
  cellId: string | null;
  textarea: HTMLTextAreaElement | null;
  begin: (cellId: string, textarea: HTMLTextAreaElement) => void;
  end: (cellId: string) => void;
}

export const useMarkdownEditStore = create<MarkdownEditState>((set, get) => ({
  cellId: null,
  textarea: null,
  begin: (cellId, textarea) => set({ cellId, textarea }),
  end: (cellId) => {
    if (get().cellId === cellId) set({ cellId: null, textarea: null });
  },
}));
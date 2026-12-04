import { createContext, useContext } from "react";

/**
 * The tab a notebook view shows, and whether it is on screen.  The views
 * of recently used tabs stay mounted, hidden behind the active one
 * (components/NotebookStack.tsx), so components inside a view read their
 * own tab through this.  Outside a view tabId is null and they read the
 * active tab.
 */
export interface TabScope {
  tabId: string | null;
  visible: boolean;
}

export const TabScopeContext = createContext<TabScope>({ tabId: null, visible: true });

export function useTabScope(): TabScope {
  return useContext(TabScopeContext);
}

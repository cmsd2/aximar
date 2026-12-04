import { create } from "zustand";
import type { Cell } from "../types/notebook";
import type { SessionStatus } from "../types/maxima";
import { nextSelection, type SelectHow } from "../lib/selection-utils";
import { fromBackend, hasPendingSync } from "../lib/dirty-inputs";
import { useTabScope } from "./tabScope";

export type Theme = "auto" | "light" | "paper" | "dark" | "night";
export type CellStyle = "card" | "bracket";
export type AutocompleteMode = "hint" | "snippet" | "active-hint";

export interface NotebookTab {
  type: "notebook";
  id: string;
  title: string;
  cells: Cell[];
  sessionStatus: SessionStatus;
  activeCellId: string | null;
  selectedCellIds: string[];
  filePath: string | null;
  isDirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  closePending: boolean;
  pendingCursorMove: { cellId: string; pos: number } | null;
  /** The caret between two cells, where typing starts a new cell (see CellGap) */
  insertionPoint: InsertionPoint | null;
  /** Whether the notebook is trusted for dangerous function execution. */
  trusted: boolean;
  /** Dangerous functions detected when the notebook needs trust. Drives the trust banner. */
  pendingTrustFunctions: string[] | null;
}

/** A place between cells: after the cell `after`, or above the first cell when null */
export interface InsertionPoint {
  after: string | null;
}

export interface PlotTab {
  type: "plot";
  id: string;
  title: string;
  filePath: string | null;
  plotData: string;
  isDirty: false;
  closePending: boolean;
}

export type Tab = NotebookTab | PlotTab;

function createDefaultTab(id: string): NotebookTab {
  return {
    type: "notebook",
    id,
    // Empty until the notebook has a file; shown with displayTitle
    title: "",
    cells: [],
    sessionStatus: "Stopped",
    activeCellId: null,
    selectedCellIds: [],
    filePath: null,
    isDirty: false,
    canUndo: false,
    canRedo: false,
    closePending: false,
    pendingCursorMove: null,
    insertionPoint: null,
    trusted: true,
    pendingTrustFunctions: null,
  };
}

interface NotebookState {
  notebooks: Record<string, Tab>;
  activeNotebookId: string | null;

  // Global settings (not per-notebook)
  theme: Theme;
  cellStyle: CellStyle;
  autocompleteMode: AutocompleteMode;
  /** Suggestion chips under results; Settings can turn them off */
  showSuggestions: boolean;
  /** How many recently used notebook tabs stay drawn (NotebookStack.tsx) */
  keptTabs: number;

  // --- Tab lifecycle ---
  addTab: (id: string, title?: string) => void;
  addPlotTab: (id: string, title: string, plotData: string, filePath: string | null) => void;
  removeTab: (id: string) => void;
  setActiveTab: (id: string) => void;

  // --- Per-notebook state derived from active tab (backward-compatible) ---

  // Local-first cell input editing (not sent to backend immediately)
  updateCellInput: (id: string, input: string) => void;
  // Insert text into the active cell (local-first, for command palette)
  insertTextInActiveCell: (text: string) => void;

  // UI-only state setters
  setSessionStatus: (status: SessionStatus) => void;
  setSessionStatusForNotebook: (notebookId: string, status: SessionStatus) => void;
  setTheme: (theme: Theme) => void;
  setCellStyle: (style: CellStyle) => void;
  setAutocompleteMode: (mode: AutocompleteMode) => void;
  setShowSuggestions: (show: boolean) => void;
  setKeptTabs: (count: number) => void;
  setActiveCellId: (id: string | null) => void;
  setSelectedCellIds: (ids: string[]) => void;
  clearSelection: () => void;
  /** Change the selection as a click on `cellId` does (see nextSelection) */
  selectCell: (cellId: string, how: SelectHow) => void;
  /** Set a notebook's file path and the tab title that follows from it. */
  setNotebookPath: (notebookId: string, path: string | null) => void;
  setClosePending: (notebookId: string, pending: boolean) => void;
  setPendingTrustFunctions: (notebookId: string, functions: string[] | null) => void;
  markClean: () => void;
  markNotebookClean: (notebookId: string) => void;
  markNotebookDirty: (notebookId: string) => void;
  setPendingCursorMove: (move: { cellId: string; pos: number }) => void;
  clearPendingCursorMove: () => void;
  /** Place the caret between two cells, or remove it with null */
  setInsertionPoint: (point: InsertionPoint | null) => void;

  // Apply full state from backend events
  applyBackendState: (
    notebookId: string,
    cells: Cell[],
    effect: string,
    cellId?: string,
    canUndo?: boolean,
    canRedo?: boolean,
    trusted?: boolean
  ) => void;
}

/** Update a notebook tab within the state. No-ops for non-notebook tabs. */
function updateNotebookTab(
  notebooks: Record<string, Tab>,
  id: string,
  updater: (tab: NotebookTab) => Partial<NotebookTab>
): Record<string, Tab> {
  const tab = notebooks[id];
  if (!tab || tab.type !== "notebook") return notebooks;
  return { ...notebooks, [id]: { ...tab, ...updater(tab) } };
}

/** Update any tab (shared fields like closePending). */
function updateAnyTab(
  notebooks: Record<string, Tab>,
  id: string,
  updater: (tab: Tab) => Partial<Tab>
): Record<string, Tab> {
  const tab = notebooks[id];
  if (!tab) return notebooks;
  return { ...notebooks, [id]: { ...tab, ...updater(tab) } as Tab };
}

export const useNotebookStore = create<NotebookState>((set) => ({
  notebooks: {},
  activeNotebookId: null,

  theme: "auto",
  cellStyle: "card",
  autocompleteMode: "active-hint",
  showSuggestions: true,
  keptTabs: 4,

  // --- Tab lifecycle ---

  addTab: (id: string, title?: string) =>
    set((state) => {
      const tab = createDefaultTab(id);
      if (title) tab.title = title;
      const notebooks = { ...state.notebooks, [id]: tab };
      return {
        notebooks,
        activeNotebookId: state.activeNotebookId ?? id,
      };
    }),

  addPlotTab: (id: string, title: string, plotData: string, filePath: string | null) =>
    set((state) => {
      const tab: PlotTab = {
        type: "plot",
        id,
        title,
        plotData,
        filePath,
        isDirty: false,
        closePending: false,
      };
      return {
        notebooks: { ...state.notebooks, [id]: tab },
        activeNotebookId: id,
      };
    }),

  removeTab: (id: string) =>
    set((state) => {
      const { [id]: _, ...rest } = state.notebooks;
      const ids = Object.keys(rest);
      let activeNotebookId = state.activeNotebookId;
      if (activeNotebookId === id) {
        activeNotebookId = ids[0] ?? null;
      }
      return { notebooks: rest, activeNotebookId };
    }),

  setActiveTab: (id: string) =>
    set({ activeNotebookId: id }),

  // --- Active-tab mutations (backward-compatible) ---

  updateCellInput: (cellId: string, input: string) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, (tab) => ({
          cells: tab.cells.map((c) =>
            c.id === cellId ? { ...c, input } : c
          ),
          isDirty: true,
        })),
      };
    }),

  insertTextInActiveCell: (text: string) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      const tab = state.notebooks[nbId];
      if (!tab || tab.type !== "notebook" || !tab.activeCellId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, (tab) => ({
          cells: tab.cells.map((c) =>
            c.id === tab.activeCellId ? { ...c, input: c.input + text } : c
          ),
          isDirty: true,
        })),
      };
    }),

  setSessionStatus: (status: SessionStatus) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          sessionStatus: status,
        })),
      };
    }),

  setSessionStatusForNotebook: (notebookId: string, status: SessionStatus) =>
    set((state) => ({
      notebooks: updateNotebookTab(state.notebooks, notebookId, () => ({
        sessionStatus: status,
      })),
    })),

  setTheme: (theme: Theme) => set({ theme }),
  setCellStyle: (cellStyle: CellStyle) => set({ cellStyle }),
  setAutocompleteMode: (autocompleteMode: AutocompleteMode) =>
    set({ autocompleteMode }),
  setShowSuggestions: (showSuggestions: boolean) => set({ showSuggestions }),
  setKeptTabs: (keptTabs: number) => set({ keptTabs }),

  setActiveCellId: (id: string | null) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          activeCellId: id,
        })),
      };
    }),

  setSelectedCellIds: (ids: string[]) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          selectedCellIds: ids,
        })),
      };
    }),

  clearSelection: () =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          selectedCellIds: [],
        })),
      };
    }),

  selectCell: (cellId: string, how: SelectHow) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      const tab = state.notebooks[nbId];
      if (!tab || tab.type !== "notebook") return state;
      const selectedCellIds = nextSelection(tab.cells, tab.selectedCellIds, cellId, how);
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({ selectedCellIds })),
      };
    }),

  setNotebookPath: (notebookId: string, path: string | null) =>
    set((state) => ({
      notebooks: updateNotebookTab(state.notebooks, notebookId, () => ({
        filePath: path,
        title: path ? (path.split("/").pop()?.split("\\").pop() ?? "") : "",
      })),
    })),

  setClosePending: (notebookId: string, pending: boolean) =>
    set((state) => ({
      notebooks: updateAnyTab(state.notebooks, notebookId, () => ({
        closePending: pending,
      })),
    })),

  setPendingTrustFunctions: (notebookId: string, functions: string[] | null) =>
    set((state) => ({
      notebooks: updateNotebookTab(state.notebooks, notebookId, () => ({
        pendingTrustFunctions: functions,
      })),
    })),

  markClean: () =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          isDirty: false,
        })),
      };
    }),

  markNotebookClean: (notebookId: string) =>
    set((state) => ({
      notebooks: updateNotebookTab(state.notebooks, notebookId, () => ({
        isDirty: false,
      })),
    })),

  markNotebookDirty: (notebookId: string) =>
    set((state) => ({
      notebooks: updateNotebookTab(state.notebooks, notebookId, () => ({
        isDirty: true,
      })),
    })),

  setInsertionPoint: (point: InsertionPoint | null) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({ insertionPoint: point })),
      };
    }),

  setPendingCursorMove: (move: { cellId: string; pos: number }) =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          pendingCursorMove: move,
        })),
      };
    }),

  clearPendingCursorMove: () =>
    set((state) => {
      const nbId = state.activeNotebookId;
      if (!nbId) return state;
      return {
        notebooks: updateNotebookTab(state.notebooks, nbId, () => ({
          pendingCursorMove: null,
        })),
      };
    }),

  applyBackendState: (
    notebookId: string,
    cells: Cell[],
    effect: string,
    cellId?: string,
    canUndo?: boolean,
    canRedo?: boolean,
    trusted?: boolean
  ) =>
    fromBackend(() => set((state) => {
      const tab = state.notebooks[notebookId];
      if (!tab || tab.type !== "notebook") return state;

      // Merge backend cells with local state.  Adopt the backend's input
      // by default — external mutations (MCP update_cell, undo/redo, load)
      // need to land in the editor.  The one exception is when the user
      // has an unflushed local edit for that cell: keep local so a backend
      // echo of an earlier debounced sync doesn't revert in-flight typing.
      const isReplace = effect === "notebook_replaced";
      const mergedCells = cells.map((backendCell) => {
        const localCell = tab.cells.find((c) => c.id === backendCell.id);
        const keepLocal =
          !isReplace && localCell && hasPendingSync(notebookId, backendCell.id);
        const input = keepLocal ? localCell.input : backendCell.input;
        return {
          ...backendCell,
          input,
        };
      });

      // Auto-activate newly added cells; on notebook replace, activate the first cell
      let newActiveCellId = tab.activeCellId;
      if (effect === "cell_added" && cellId) {
        newActiveCellId = cellId;
      } else if (isReplace && mergedCells.length > 0) {
        newActiveCellId = mergedCells[0].id;
      }

      const updatedTab: NotebookTab = {
        ...tab,
        cells: mergedCells,
        activeCellId: newActiveCellId,
        isDirty: isReplace ? false : true,
        canUndo: canUndo ?? tab.canUndo,
        canRedo: canRedo ?? tab.canRedo,
        trusted: trusted ?? tab.trusted,
        // Clear pending trust prompt when notebook becomes trusted
        pendingTrustFunctions: (trusted ?? tab.trusted) ? null : tab.pendingTrustFunctions,
        // The path and title change only with path_changed events
      };

      return {
        notebooks: { ...state.notebooks, [notebookId]: updatedTab },
      };
    })),
}));

// ── Selectors ──────────────────────────────────────────────────────

/** Stable fallback so selectors don't create new objects on every call. */
const EMPTY_TAB: NotebookTab = Object.freeze(createDefaultTab("")) as NotebookTab;

/** Return the active tab (any type), or null. */
export function useActiveAnyTab(): Tab | null {
  return useNotebookStore((s) => {
    const id = s.activeNotebookId;
    if (!id) return null;
    return s.notebooks[id] ?? null;
  });
}

/**
 * Return the notebook tab: inside a notebook view the tab it shows, which
 * may be hidden (tabScope.ts), elsewhere the active tab.  Returns a stable
 * empty tab when there is none or it isn't a notebook.
 */
export function useActiveTab(): NotebookTab {
  const { tabId } = useTabScope();
  return useNotebookStore((s) => {
    const id = tabId ?? s.activeNotebookId;
    if (!id) return EMPTY_TAB;
    const tab = s.notebooks[id];
    if (!tab || tab.type !== "notebook") return EMPTY_TAB;
    return tab;
  });
}

// Convenience selectors that mirror the old flat store shape
export const useCells = () => useActiveTab().cells;
export const useSessionStatus = () => useActiveTab().sessionStatus;
export const useActiveCellId = () => useActiveTab().activeCellId;
export const useSelectedCellIds = () => useActiveTab().selectedCellIds;
export const useFilePath = () => useActiveTab().filePath;
export const useIsDirty = () => useActiveTab().isDirty;
export const useCanUndo = () => useActiveTab().canUndo;
export const useCanRedo = () => useActiveTab().canRedo;
export const useTrusted = () => useActiveTab().trusted;

/** Get active tab state from outside React (callbacks, event handlers). */
export function getActiveTabState(): NotebookTab {
  const state = useNotebookStore.getState();
  const id = state.activeNotebookId;
  if (!id) return createDefaultTab("");
  const tab = state.notebooks[id];
  if (!tab || tab.type !== "notebook") return createDefaultTab("");
  return tab;
}

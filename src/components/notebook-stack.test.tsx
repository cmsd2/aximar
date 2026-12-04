// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, useEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nProvider } from "@lingui/react";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// How many times each cell's view mounted
const mounts = vi.hoisted(() => new Map<string, number>());
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: vi.fn() }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ message: vi.fn(), ask: vi.fn(), open: vi.fn(), save: vi.fn() }));
vi.mock("../hooks/useMaxima", () => ({
  useMaxima: () => ({ executeCell: vi.fn(), runAll: vi.fn(), restartSession: vi.fn() }),
}));
// The cells: a stand-in that counts its mounts
vi.mock("./Cell", () => ({
  Cell: ({ cell }: { cell: { id: string; input: string } }) => {
    useEffect(() => {
      mounts.set(cell.input, (mounts.get(cell.input) ?? 0) + 1);
    }, [cell.input]);
    return <div className="cell" data-cell-id={cell.id}>{cell.input}</div>;
  },
}));

import { i18n } from "../lib/i18n";
import { cellElement } from "../lib/cell-element";
import { keepMounted } from "../lib/mounted-tabs";
import { useNotebookStore } from "../store/notebookStore";
import type { Cell } from "../types/notebook";
import { NotebookStack } from "./NotebookStack";

/** Open a tab whose one cell has the given id and text */
function open(tabId: string, cellId = `${tabId}-cell`, input = `${tabId} input`) {
  const store = useNotebookStore.getState();
  store.addTab(tabId);
  const cell = { id: cellId, cellType: "code", input, output: null, status: "idle" } as Cell;
  useNotebookStore.setState((s) => ({
    notebooks: { ...s.notebooks, [tabId]: { ...s.notebooks[tabId], cells: [cell] } as typeof s.notebooks[string] },
  }));
}

describe("keepMounted", () => {
  it("puts the active tab first, keeps the tabs used before it, and drops closed ones", () => {
    expect(keepMounted([], "a", ["a", "b"], 4)).toEqual(["a"]);
    expect(keepMounted(["a"], "b", ["a", "b"], 4)).toEqual(["b", "a"]);
    expect(keepMounted(["b", "a"], "a", ["a", "b"], 4)).toEqual(["a", "b"]);
    expect(keepMounted(["a", "b"], "a", ["a"], 4)).toEqual(["a"]);
  });

  it("drops the least recently used tab past the limit", () => {
    expect(keepMounted(["c", "b", "a"], "d", ["a", "b", "c", "d"], 3)).toEqual(["d", "c", "b"]);
  });

  it("keeps the active tab even with a limit below 1", () => {
    expect(keepMounted(["a"], "b", ["a", "b"], 0)).toEqual(["b"]);
  });

  it("keeps the mounted tabs when a plot tab, not a notebook, is active", () => {
    expect(keepMounted(["b", "a"], "plot", ["a", "b"], 4)).toEqual(["b", "a"]);
  });
});

describe("the notebook views of recently used tabs", () => {
  let div: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    mounts.clear();
    useNotebookStore.setState({ notebooks: {}, activeNotebookId: null, keptTabs: 4 });
    div = document.createElement("div");
    document.body.appendChild(div);
    root = createRoot(div);
  });

  afterEach(() => {
    act(() => root.unmount());
    div.remove();
  });

  const render = () =>
    act(() =>
      root.render(
        <I18nProvider i18n={i18n}>
          <NotebookStack />
        </I18nProvider>,
      ),
    );
  const switchTo = (id: string) => act(() => useNotebookStore.getState().setActiveTab(id));
  const shown = () => Array.from(div.querySelectorAll(".notebook:not(.notebook-hidden)")).map((n) => n.textContent);
  const hidden = () => Array.from(div.querySelectorAll(".notebook.notebook-hidden")).map((n) => n.textContent);

  it("each show their own tab's cells, the active one alone on screen", () => {
    open("a");
    open("b");
    render();
    switchTo("b");
    expect(shown()).toEqual(["b input"]);
    expect(hidden()).toEqual(["a input"]);
  });

  it("stay mounted, so switching back draws nothing again", () => {
    open("a");
    open("b");
    render();
    switchTo("b");
    switchTo("a");
    switchTo("b");
    expect(mounts.get("a input")).toBe(1);
    expect(mounts.get("b input")).toBe(1);
    expect(shown()).toEqual(["b input"]);
  });

  it("keep four tabs, unmounting the least recently used", () => {
    for (const id of ["a", "b", "c", "d", "e"]) open(id);
    render();
    for (const id of ["b", "c", "d", "e"]) switchTo(id);
    expect(div.querySelectorAll(".notebook")).toHaveLength(4);
    expect(div.textContent).not.toContain("a input");
    switchTo("a");
    expect(mounts.get("a input")).toBe(2);
    expect(div.textContent).not.toContain("b input");
  });

  it("show a tab opened after they mounted, and the cells that arrive in it", () => {
    // What the template chooser does: a new tab, made active, then filled
    open("a");
    render();
    act(() => {
      useNotebookStore.getState().addTab("t");
      useNotebookStore.getState().setActiveTab("t");
    });
    expect(shown()).toEqual([""]);
    act(() => open("t"));
    expect(shown()).toEqual(["t input"]);
    expect(hidden()).toEqual(["a input"]);
  });

  it("keep as many tabs as Settings says", () => {
    for (const id of ["a", "b", "c"]) open(id);
    render();
    for (const id of ["b", "c"]) switchTo(id);
    expect(div.querySelectorAll(".notebook")).toHaveLength(3);
    act(() => useNotebookStore.getState().setKeptTabs(1));
    switchTo("a");
    expect(div.querySelectorAll(".notebook")).toHaveLength(1);
    expect(shown()).toEqual(["a input"]);
  });

  it("go when their tab closes", () => {
    open("a");
    open("b");
    render();
    switchTo("b");
    act(() => useNotebookStore.getState().removeTab("a"));
    expect(div.querySelectorAll(".notebook")).toHaveLength(1);
    expect(shown()).toEqual(["b input"]);
  });

  it("are all hidden while a plot tab is active", () => {
    open("a");
    render();
    act(() => useNotebookStore.getState().addPlotTab("p", "Plot", "{}", null));
    switchTo("p");
    expect(shown()).toEqual([]);
    expect(hidden()).toEqual(["a input"]);
  });

  it("let a lookup by cell id find the cell on screen when two tabs share an id", () => {
    // The same file opened in two tabs
    open("a", "same", "a input");
    open("b", "same", "b input");
    render();
    switchTo("b");
    expect(cellElement("same")?.textContent).toBe("b input");
    switchTo("a");
    expect(cellElement("same")?.textContent).toBe("a input");
  });
});

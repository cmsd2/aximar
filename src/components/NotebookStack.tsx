import { memo, useMemo, useState } from "react";
import { useNotebookStore } from "../store/notebookStore";
import { TabScopeContext } from "../store/tabScope";
import { keepMounted, sameIds } from "../lib/mounted-tabs";
import { Notebook } from "./Notebook";

interface NotebookStackProps {
  onViewDocs?: (name: string) => void;
}

/**
 * The views of the active notebook tab and of the tabs used just before
 * it, all but the active one hidden.
 */
export function NotebookStack({ onViewDocs }: NotebookStackProps) {
  const activeId = useNotebookStore((s) => s.activeNotebookId);
  // How many to keep, from Settings.  Drawing a notebook's cells and charts
  // again is what makes switching to a tab slow; a kept view of a notebook
  // full of charts costs some tens of MB.
  const keptTabs = useNotebookStore((s) => s.keptTabs);
  // Joined, so the selector returns a value that compares equal while the
  // set of tabs is unchanged
  const openIds = useNotebookStore((s) =>
    Object.values(s.notebooks)
      .filter((tab) => tab.type === "notebook")
      .map((tab) => tab.id)
      .join("\n"),
  );
  const open = openIds === "" ? [] : openIds.split("\n");

  const [mounted, setMounted] = useState<string[]>([]);
  const next = keepMounted(mounted, activeId, open, keptTabs);
  if (!sameIds(next, mounted)) setMounted(next);

  // No tabs: the empty notebook
  if (activeId === null) return <Notebook onViewDocs={onViewDocs} />;

  // In the tabs' order, which doesn't change on a switch: moving a view
  // in the page would lose its scroll position
  return (
    <>
      {open
        .filter((id) => next.includes(id))
        .map((id) => (
          <ScopedNotebook key={id} tabId={id} visible={id === activeId} onViewDocs={onViewDocs} />
        ))}
    </>
  );
}

interface ScopedNotebookProps extends NotebookStackProps {
  tabId: string;
  visible: boolean;
}

/** One tab's view.  Memoised, so a switch redraws only the two views it shows and hides */
const ScopedNotebook = memo(function ScopedNotebook({ tabId, visible, onViewDocs }: ScopedNotebookProps) {
  const scope = useMemo(() => ({ tabId, visible }), [tabId, visible]);
  return (
    <TabScopeContext.Provider value={scope}>
      <Notebook onViewDocs={onViewDocs} />
    </TabScopeContext.Provider>
  );
});

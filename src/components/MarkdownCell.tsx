import { useState, useRef, useEffect, useCallback } from "react";
import ReactMarkdown from "react-markdown";
import { useLingui } from "@lingui/react/macro";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import { remarkDisplayMath } from "../lib/remark-display-math";
import type { Cell as CellType } from "../types/notebook";
import { getActiveTabState, useActiveTab, useNotebookStore } from "../store/notebookStore";
import { useTabScope } from "../store/tabScope";
import { afterRun, gapBeside, goTo } from "../lib/cell-caret";
import { useFindStore } from "../store/findStore";
import { nbDeleteCell } from "../lib/notebook-commands";
import { IconCheck, IconPencil, IconX } from "./ui/icons";
// Format bar: the textarea being edited, and the editor keys of the format commands
import { useMarkdownEditStore } from "../store/markdownEditStore";
import { COMMANDS } from "../commands/registry";
import { currentPlatform, matches } from "../commands/shortcut";
import { useRunCommand } from "../commands/useCommands";
import { continueList } from "../lib/markdown-format";
import { editTextarea } from "../lib/markdown-edit";
import { MarkdownLink } from "./MarkdownLink";

/** Links show their address and open outside the window (MarkdownLink.tsx) */
const MARKDOWN_COMPONENTS = { a: MarkdownLink };

interface MarkdownCellProps {
  cell: CellType;
  selectBracket?: React.ReactNode;
}

export function MarkdownCell({ cell, selectBracket }: MarkdownCellProps) {
  const { t } = useLingui();
  const [editing, setEditing] = useState(false);
  const cellRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const updateCellInput = useNotebookStore((s) => s.updateCellInput);
  const cells = useActiveTab().cells;
  const cellCount = cells.length;
  const hasFindMatch = useFindStore((s) => s.matches.some((m) => m.cellId === cell.id));
  const runCommand = useRunCommand();

  // A cursor move into this cell (a new cell, an arrow key from a gap)
  // opens it for editing with the cursor there
  const cursorAt = useRef<number | null>(null);
  const pendingMove = useActiveTab().pendingCursorMove;
  const { visible } = useTabScope();
  useEffect(() => {
    if (!visible || !pendingMove || pendingMove.cellId !== cell.id) return;
    cursorAt.current = pendingMove.pos;
    useNotebookStore.getState().clearPendingCursorMove();
    setEditing(true);
  }, [visible, pendingMove, cell.id]);

  useEffect(() => {
    if (editing && textareaRef.current) {
      const ta = textareaRef.current;
      ta.focus();
      if (cursorAt.current !== null) {
        const pos = Math.min(cursorAt.current, ta.value.length);
        ta.setSelectionRange(pos, pos);
        cursorAt.current = null;
      }
      ta.style.height = "auto";
      ta.style.height = ta.scrollHeight + "px";
    }
  }, [editing]);

  // Format bar: while this cell is being edited, the format commands act on its textarea
  useEffect(() => {
    if (!editing || !textareaRef.current) return;
    const store = useMarkdownEditStore.getState();
    store.begin(cell.id, textareaRef.current);
    return () => store.end(cell.id);
  }, [editing, cell.id]);

  const handleBlur = useCallback(() => {
    setEditing(false);
  }, []);

  const handleChange = useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => {
      updateCellInput(cell.id, e.target.value);
      const ta = e.target;
      ta.style.height = "auto";
      ta.style.height = ta.scrollHeight + "px";
    },
    [cell.id, updateCellInput]
  );

  // The next cell, or after the last one the caret below it
  const focusNextCell = useCallback(() => {
    goTo(afterRun(getActiveTabState().cells, cell.id));
  }, [cell.id]);

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      const ta = e.currentTarget;
      const collapsed = ta.selectionStart === ta.selectionEnd;
      const plain = !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey;
      if (e.key === "Escape") {
        e.preventDefault();
        setEditing(false);
      } else if (
        plain &&
        collapsed &&
        ((e.key === "ArrowUp" && !ta.value.slice(0, ta.selectionStart).includes("\n")) ||
          (e.key === "ArrowDown" && !ta.value.slice(ta.selectionEnd).includes("\n")))
      ) {
        // From the first or last line, to the caret in the gap beside the cell
        const point = gapBeside(getActiveTabState().cells, cell.id, e.key === "ArrowUp" ? "up" : "down");
        if (point) {
          e.preventDefault();
          setEditing(false);
          useNotebookStore.getState().setInsertionPoint(point);
        }
      } else if (e.key === "Enter" && plain && !e.nativeEvent.isComposing) {
        // In a list, the next item, or the end of the list on an empty one
        const edit = continueList(ta.value, ta.selectionStart, ta.selectionEnd);
        if (edit) {
          e.preventDefault();
          editTextarea(ta, edit);
        }
      } else if (e.key === "Enter" && e.shiftKey) {
        e.preventDefault();
        setEditing(false);
        requestAnimationFrame(focusNextCell);
      } else if (e.metaKey || e.ctrlKey) {
        // Format bar: the keys of the format commands (Mod+B, Mod+I), handled here
        // because a menu shortcut would take them from every text field
        const format = COMMANDS.find(
          (c) => c.id.startsWith("format.") && c.editorShortcut && matches(c.editorShortcut, e.nativeEvent, currentPlatform())
        );
        if (format) {
          e.preventDefault();
          void runCommand(format.id);
        }
      }
    },
    [focusNextCell, cell.id, runCommand]
  );

  return (
    <div ref={cellRef} className={`cell markdown-cell${editing ? " editing" : ""}${hasFindMatch ? " has-find-match" : ""}`}>
      {editing ? (
        <div className="markdown-cell-edit">
          <textarea
            ref={textareaRef}
            className="markdown-cell-textarea"
            value={cell.input}
            onChange={handleChange}
            onBlur={handleBlur}
            onKeyDown={handleKeyDown}
            placeholder={t({
              message: "Enter markdown...",
              comment: "Placeholder in the empty text box of a markdown cell being edited",
            })}
            rows={3}
          />
        </div>
      ) : (
        <div
          className="markdown-cell-view"
          onDoubleClick={() => setEditing(true)}
        >
          {cell.input.trim() ? (
            <ReactMarkdown
              remarkPlugins={[remarkGfm, remarkMath, remarkDisplayMath]}
              rehypePlugins={[rehypeKatex]}
              components={MARKDOWN_COMPONENTS}
            >
              {cell.input}
            </ReactMarkdown>
          ) : (
            <p className="markdown-cell-placeholder">
              {t({
                message: "Double-click to edit markdown...",
                comment: "Shown in an empty markdown cell that is not being edited",
              })}
            </p>
          )}
        </div>
      )}
      <div className="cell-actions">
        <button
          className={`cell-btn ${editing ? "run-btn" : "edit-btn"}`}
          onMouseDown={(e) => {
            e.preventDefault();
            e.stopPropagation();
            setEditing(!editing);
          }}
          title={
            editing
              ? t({
                  message: "Done editing (Escape)",
                  comment: "Tooltip of the tick button on a markdown cell being edited: shows the rendered text. Escape is the key; keep it as it is",
                })
              : t({
                  message: "Edit markdown",
                  comment: "Tooltip of the pencil button on a markdown cell: opens its text for editing",
                })
          }
        >
          {editing ? <IconCheck size={14} stroke={1.75} aria-hidden="true" /> : <IconPencil size={14} stroke={1.75} aria-hidden="true" />}
        </button>
        {cellCount > 1 && (
          <button
            className="cell-btn delete-btn"
            onClick={() => nbDeleteCell(cell.id)}
            title={t({ message: "Delete cell", comment: "Tooltip of the cross button that deletes a cell" })}
          >
            <IconX size={14} stroke={1.75} aria-hidden="true" />
          </button>
        )}
      </div>
      {selectBracket}
    </div>
  );
}
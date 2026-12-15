// src/lib/markdown-edit.ts
import { useMarkdownEditStore } from "../store/markdownEditStore";
import type { Edit } from "./markdown-format";

/** Make an edit in a textarea as typing would, so the browser can undo it */
export function editTextarea(ta: HTMLTextAreaElement, edit: Edit): void {
  ta.focus();
  ta.setSelectionRange(edit.from, edit.to);
  const done =
    edit.insert === "" ? document.execCommand("delete") : document.execCommand("insertText", false, edit.insert);
  if (!done) {
    ta.setRangeText(edit.insert, edit.from, edit.to, "end");
    ta.dispatchEvent(new Event("input", { bubbles: true }));
  }
  ta.setSelectionRange(edit.selStart, edit.selEnd);
}

export function formatEditing(make: (value: string, start: number, end: number) => Edit): boolean {
  const { textarea: ta } = useMarkdownEditStore.getState();
  if (!ta) return false;
  editTextarea(ta, make(ta.value, ta.selectionStart, ta.selectionEnd));
  return true;
}

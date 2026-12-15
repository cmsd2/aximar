// src/lib/markdown-edit.ts
import { useMarkdownEditStore } from "../store/markdownEditStore";
import type { Edit } from "./markdown-format";

export function formatEditing(make: (value: string, start: number, end: number) => Edit): boolean {
  const { textarea: ta } = useMarkdownEditStore.getState();
  if (!ta) return false;
  const edit = make(ta.value, ta.selectionStart, ta.selectionEnd);
  ta.focus();
  ta.setSelectionRange(edit.from, edit.to);
  const done =
    edit.insert === "" ? document.execCommand("delete") : document.execCommand("insertText", false, edit.insert);
  if (!done) {
    ta.setRangeText(edit.insert, edit.from, edit.to, "end");
    ta.dispatchEvent(new Event("input", { bubbles: true }));
  }
  ta.setSelectionRange(edit.selStart, edit.selEnd);
  return true;
}
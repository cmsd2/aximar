// Every icon the window uses, from Tabler (@tabler/icons-react), with
// where it's used.  Import icons from here, never from Tabler itself:
// scripts/check-css-tokens.mjs fails on a direct import, and the
// Foundations icons story lists this file.  Sizes: 14px inline in text,
// 16px in buttons and lists, 20px in the toolbar; stroke 1.75.

/** The type of an icon component, for props that take one */
export type { Icon } from "@tabler/icons-react";

/** Settings sidebar: General */
export { IconAdjustments } from "@tabler/icons-react";
/** Settings sidebar: Notebook */
export { IconNotebook } from "@tabler/icons-react";
/** Settings sidebar: Maxima.  Format bar: formula */
export { IconMathFunction } from "@tabler/icons-react";
/** Settings sidebar: Printing */
export { IconPrinter } from "@tabler/icons-react";
/** Settings sidebar: AI assistants */
export { IconPlugConnected } from "@tabler/icons-react";
/** Settings sidebar: Translation */
export { IconLanguage } from "@tabler/icons-react";
/** Close buttons: the Settings window */
export { IconX } from "@tabler/icons-react";
/** StatusBox: ok */
export { IconCircleCheck } from "@tabler/icons-react";
/** StatusBox: warn and err */
export { IconAlertTriangle } from "@tabler/icons-react";
/** StatusBox: info */
export { IconInfoCircle } from "@tabler/icons-react";
/** StatusBox: busy, spinning */
export { IconLoader2 } from "@tabler/icons-react";
/** The + in the margin between two cells, which opens a menu of cell types */
export { IconPlus } from "@tabler/icons-react";
/** Toolbar: Run All */
export { IconPlayerTrackNext } from "@tabler/icons-react";
/** Toolbar and running cells: Interrupt */
export { IconPlayerStop } from "@tabler/icons-react";
/** Toolbar: Restart */
export { IconRefresh } from "@tabler/icons-react";
/** Toolbar: the variables panel */
export { IconVariable } from "@tabler/icons-react";
/** Toolbar: the docs panel */
export { IconBook } from "@tabler/icons-react";
/** Toolbar: the log panel */
export { IconListDetails } from "@tabler/icons-react";
/** Toolbar: Settings */
export { IconSettings } from "@tabler/icons-react";
/** Cell actions and the find bar: move up, previous match */
export { IconChevronUp } from "@tabler/icons-react";
/** Cell actions and the find bar: move down, next match */
export { IconChevronDown } from "@tabler/icons-react";
/** Cell actions: run */
export { IconPlayerPlay } from "@tabler/icons-react";
/** Markdown and raw cells: edit */
export { IconPencil } from "@tabler/icons-react";
/** Markdown cells: done editing */
export { IconCheck } from "@tabler/icons-react";
/** Find bar: match case */
export { IconLetterCase } from "@tabler/icons-react";
/** Find bar: show or hide the replace row */
export { IconReplace } from "@tabler/icons-react";
/** Docs panel: back */
export { IconArrowLeft } from "@tabler/icons-react";
/** Docs panel: forward */
export { IconArrowRight } from "@tabler/icons-react";
/** A failed cell's output: before the error's title, or Maxima's text when Aximar has no explanation */
export { IconAlertCircle } from "@tabler/icons-react";
/** A failed cell's output: before the suggestion of what to try */
export { IconBulb } from "@tabler/icons-react";
/** Format bar: bold */
export { IconBold } from "@tabler/icons-react";
/** Format bar: italic */
export { IconItalic } from "@tabler/icons-react";
/** Format bar: strikethrough */
export { IconStrikethrough } from "@tabler/icons-react";
/** Format bar: code */
export { IconCode } from "@tabler/icons-react";
/** Format bar: heading 1 */
export { IconH1 } from "@tabler/icons-react";
/** Format bar: heading 2 */
export { IconH2 } from "@tabler/icons-react";
/** Format bar: heading 3 */
export { IconH3 } from "@tabler/icons-react";
/** Format bar: bulleted list */
export { IconList } from "@tabler/icons-react";
/** Format bar: numbered list */
export { IconListNumbers } from "@tabler/icons-react";
/** Format bar: quote */
export { IconQuote } from "@tabler/icons-react";
/** Format bar: link */
export { IconLink } from "@tabler/icons-react";
/** A link's address box: open the link in the browser or mail app */
export { IconExternalLink } from "@tabler/icons-react";
/** A link's address box: copy the address */
export { IconCopy } from "@tabler/icons-react";

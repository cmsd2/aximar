# Markdown format bar

A row of buttons under the toolbar that formats the text of the Markdown cell being edited: bold, italic, strikethrough, code, formula, three heading levels, bulleted and numbered lists, quote and link.

## Behaviour

- The bar is shown on every notebook tab. Its buttons are enabled only while a Markdown cell is open for editing, and greyed out otherwise.
- The buttons keep the focus in the cell's text, so a click never closes the editing.
- With a selection, an inline format wraps it, and a second click on the same format removes it. Without one, the format opens at the cursor, ready to type in.
- Heading, list and quote formats act on the line at the cursor, or on every selected line.
- Link turns the selected text into a Markdown link whose address starts `https://`, with the cursor after it to type the rest. Without a scheme the address would be relative, and the cell's link couldn't open it.
- Ctrl+B (Cmd+B on macOS) and Ctrl+I (Cmd+I) do the same as Bold and Italic. They are the cell's own keys, so the menu bar never binds them.
- The formula format writes LaTeX between dollar signs, which the cell's view renders with KaTeX.
- Return on a list item starts the next one with the same marker: the next number in a numbered list, an empty box in a task list. The text after the cursor moves into the new item. Return on an item with no text ends the list, leaving a blank line so the next paragraph stays out of the last item. Return in a fenced code block, or on a `- - -` rule, only breaks the line. `continueList` in `markdown-format.ts` does this, called from the cell's key handler.

## How it is built

The formats are commands in the command list (`src/commands/registry.ts`), with ids starting `format.`. They have no menu, so they are reached from the bar and from the command palette. The palette lists them only while a Markdown cell is open for editing, as it leaves out any disabled command.

| Part | File | What it does |
|---|---|---|
| Text transforms | `src/lib/markdown-format.ts` | Pure functions: text and selection in, new text and selection out. Tested in `markdown-format.test.ts` |
| Active textarea | `src/store/markdownEditStore.ts` | Which Markdown cell is open for editing, and its textarea |
| Applying a format | `src/lib/markdown-edit.ts` | Runs a transform on the active textarea, as an edit the browser can undo |
| The bar | `src/components/FormatBar.tsx` | One button per command, built from the command list |
| Command state | `src/commands/registry.ts` | `markdownEditing` in `CommandState`, true while a Markdown cell is open for editing |

The bar's buttons are the design library's `Button`, quiet, with Tabler icons from `src/components/ui/icons.ts`. The bar takes the toolbar's shade, and it is left out of a printed notebook.

## Translating

Each button's label is a catalog string with a `max-length:24` note, and the bar has a name for screen readers. They are in `locales/messages.pot` and every language's `.po`, like the rest of the window's text.

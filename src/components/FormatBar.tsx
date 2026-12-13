import { Fragment } from "react";
import { useLingui } from "@lingui/react/macro";
import { command, isEnabled } from "../commands/registry";
import { formatShortcut } from "../commands/shortcut";
import { useCommandState, useRunCommand } from "../commands/useCommands";
import { Button } from "./ui/Button";
import {
  IconBold,
  IconCode,
  IconH1,
  IconH2,
  IconH3,
  IconItalic,
  IconLink,
  IconList,
  IconListNumbers,
  IconMathFunction,
  IconQuote,
  IconStrikethrough,
  type Icon,
} from "./ui/icons";

const GROUPS: { id: string; icon: Icon }[][] = [
  [
    { id: "format.bold", icon: IconBold },
    { id: "format.italic", icon: IconItalic },
    { id: "format.strike", icon: IconStrikethrough },
    { id: "format.code", icon: IconCode },
    { id: "format.math", icon: IconMathFunction },
  ],
  [
    { id: "format.h1", icon: IconH1 },
    { id: "format.h2", icon: IconH2 },
    { id: "format.h3", icon: IconH3 },
  ],
  [
    { id: "format.bullets", icon: IconList },
    { id: "format.numbered", icon: IconListNumbers },
    { id: "format.quote", icon: IconQuote },
    { id: "format.link", icon: IconLink },
  ],
];

/**
 * The format bar under the toolbar: buttons for the Markdown cell being edited.
 * Each is a command from the command list; they are greyed out otherwise.
 * The buttons keep the focus in the cell's text (onMouseDown), which closes
 * the cell's editing when it leaves.
 */
export function FormatBar() {
  const { t, i18n } = useLingui();
  const state = useCommandState();
  const run = useRunCommand();
  return (
    <div
      className="format-bar"
      role="toolbar"
      aria-label={t({ message: "Markdown formatting", comment: "Screen reader name of the row of formatting buttons for Markdown cells. max-length:30" })}
    >
      {GROUPS.map((group, g) => (
        <Fragment key={g}>
          {g > 0 && <div className="toolbar-separator" />}
          {group.map(({ id, icon }) => {
            const c = command(id);
            if (!c) return null;
            const label = i18n._(c.label);
            const keys = c.shortcut ?? c.editorShortcut;
            return (
              <Button
                key={id}
                variant="quiet"
                icon={icon}
                label={label}
                title={keys ? `${label} (${formatShortcut(keys)})` : label}
                className="toolbar-icon"
                disabled={!isEnabled(c, state)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => void run(id)}
              />
            );
          })}
        </Fragment>
      ))}
    </div>
  );
}
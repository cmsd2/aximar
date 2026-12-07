// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nProvider } from "@lingui/react";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let maximized = false;
const win = {
  close: vi.fn(),
  minimize: vi.fn(),
  toggleMaximize: vi.fn(),
  isMaximized: vi.fn(async () => maximized),
  onResized: vi.fn(async () => () => {}),
};
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));

import { i18n } from "../lib/i18n";
import { WindowControls } from "./WindowControls";

/** Each button's label as code points, so an emptied glyph shows as [] */
async function glyphs(): Promise<number[][]> {
  const div = document.createElement("div");
  document.body.appendChild(div);
  root = createRoot(div);
  await act(async () =>
    root!.render(
      <I18nProvider i18n={i18n}>
        <WindowControls />
      </I18nProvider>,
    ),
  );
  return [...div.querySelectorAll("button")].map((b) => [...(b.textContent ?? "")].map((c) => c.codePointAt(0)!));
}

let root: Root | null = null;

afterEach(async () => {
  if (root) await act(async () => root!.unmount());
  root = null;
  document.body.innerHTML = "";
  maximized = false;
});

// The code points are written out here, not imported, so a test still
// fails if the component's own constants lose their characters.
describe("the Windows caption buttons", () => {
  it("draw Segoe Fluent Icons' minimise, maximise and close glyphs", async () => {
    expect(await glyphs()).toEqual([[0xe921], [0xe922], [0xe8bb]]);
  });

  it("draw the restore glyph while the window is maximised", async () => {
    maximized = true;
    expect(await glyphs()).toEqual([[0xe921], [0xe923], [0xe8bb]]);
  });
});

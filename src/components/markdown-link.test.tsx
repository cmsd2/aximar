// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { I18nProvider } from "@lingui/react";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const opener = vi.hoisted(() => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => opener);
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { renderToStaticMarkup } from "react-dom/server";
import { i18n } from "../lib/i18n";
import { addressKind, canOpen, MarkdownLink } from "./MarkdownLink";
import { MarkdownCell } from "./MarkdownCell";

describe("canOpen", () => {
  it("opens web and email addresses", () => {
    expect(canOpen("https://maxima.sourceforge.io/")).toBe(true);
    expect(canOpen("http://example.com")).toBe(true);
    expect(canOpen("mailto:someone@example.com")).toBe(true);
  });

  it("tells an address with no scheme from one with another scheme", () => {
    expect(addressKind("example.com/page")).toBe("no-scheme");
    expect(addressKind("url")).toBe("no-scheme");
    expect(addressKind("file:///notes.txt")).toBe("other-scheme");
    expect(addressKind("https://example.com")).toBe("openable");
  });

  it("leaves relative addresses, files and other schemes alone", () => {
    for (const address of ["url", "notes.md", "../x", "file:///etc/passwd", "data:text/html,x", ""]) {
      expect(canOpen(address), address).toBe(false);
    }
  });
});

describe("a Markdown cell", () => {
  it("draws its links with their address on hover", () => {
    const cell = { id: "m1", cellType: "markdown" as const, input: "See [the manual](https://example.com/m).", output: null, status: "idle" as const };
    const html = renderToStaticMarkup(
      <I18nProvider i18n={i18n}>
        <MarkdownCell cell={cell} />
      </I18nProvider>,
    );
    expect(html).toContain('<a href="https://example.com/m" title="https://example.com/m" class="markdown-link">the manual</a>');
  });
});

describe("a link in a Markdown cell", () => {
  let div: HTMLDivElement;
  let root: Root;
  const onDoubleClick = vi.fn();
  const onParentClick = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    div = document.createElement("div");
    document.body.appendChild(div);
    root = createRoot(div);
  });

  afterEach(() => {
    act(() => root.unmount());
    div.remove();
  });

  const render = (href: string) =>
    act(() =>
      root.render(
        <I18nProvider i18n={i18n}>
          {/* The cell's view, which a double-click opens for editing */}
          <div className="markdown-cell-view" onDoubleClick={onDoubleClick} onClick={onParentClick}>
            <MarkdownLink href={href}>the manual</MarkdownLink>
            <p id="user-content-fn-1">A footnote</p>
          </div>
        </I18nProvider>,
      ),
    );
  const link = () => div.querySelector("a")!;
  const popover = () => document.body.querySelector<HTMLElement>(".link-popover");
  const button = (text: string) =>
    Array.from(popover()?.querySelectorAll("button") ?? []).find((b) => b.textContent === text);
  const click = (el: Element) => act(() => el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true })));

  it("shows its address when hovered", () => {
    render("https://example.com/a");
    expect(link().title).toBe("https://example.com/a");
  });

  it("shows its full address on a click, and doesn't follow it", () => {
    render("https://example.com/a");
    const event = new MouseEvent("click", { bubbles: true, cancelable: true });
    act(() => link().dispatchEvent(event));
    expect(event.defaultPrevented).toBe(true);
    expect(onParentClick).not.toHaveBeenCalled();
    expect(popover()?.querySelector(".link-popover-address")?.textContent).toBe("https://example.com/a");
    expect(opener.openUrl).not.toHaveBeenCalled();
  });

  it("opens a web address in the browser only from the popover", () => {
    render("https://example.com/a");
    click(link());
    click(button("Open in browser")!);
    expect(opener.openUrl).toHaveBeenCalledWith("https://example.com/a");
    expect(popover()).toBeNull();
  });

  it("opens an email address in the mail app", () => {
    render("mailto:someone@example.com");
    click(link());
    expect(button("Open in mail app")).toBeDefined();
  });

  it("asks for https:// in front of an address with no scheme", () => {
    render("example.com/page");
    click(link());
    expect(button("Open in browser")).toBeUndefined();
    expect(popover()?.textContent).toContain("Add https:// to the start of this address to open it.");
    expect(button("Copy address")).toBeDefined();
  });

  it("names the schemes it opens for an address with another one", () => {
    render("file:///notes.txt");
    click(link());
    expect(button("Open in browser")).toBeUndefined();
    expect(popover()?.textContent).toContain("Aximar opens only addresses that start with https://, http:// or mailto:.");
  });

  it("says so when the link has no address", () => {
    render("");
    click(link());
    expect(popover()?.textContent).toContain("This link has no address.");
    expect(popover()?.querySelectorAll("button")).toHaveLength(0);
  });

  it("keeps the popover's clicks from the cell, which a double-click would edit", () => {
    render("https://example.com/a");
    click(link());
    act(() => popover()!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    expect(onDoubleClick).not.toHaveBeenCalled();
  });

  it("closes on Escape and on a click outside", () => {
    render("https://example.com/a");
    click(link());
    act(() => popover()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(popover()).toBeNull();
    click(link());
    act(() => document.body.dispatchEvent(new MouseEvent("mousedown", { bubbles: true })));
    expect(popover()).toBeNull();
  });

  it("scrolls to a footnote in the same cell instead of showing a popover", () => {
    render("#user-content-fn-1");
    const target = div.querySelector<HTMLElement>("#user-content-fn-1")!;
    target.scrollIntoView = vi.fn();
    click(link());
    expect(target.scrollIntoView).toHaveBeenCalled();
    expect(popover()).toBeNull();
  });
});

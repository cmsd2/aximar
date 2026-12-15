import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useLingui } from "@lingui/react/macro";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "./ui/Button";
import { IconCopy, IconExternalLink } from "./ui/icons";

/**
 * What a click can do with an address: open a web or email address, in the
 * browser or the mail app; nothing for one with no scheme, such as `url`
 * or `example.com/page`, which a link needs https:// in front of; nothing
 * for another scheme, such as `file:`
 */
export function addressKind(address: string): "openable" | "no-scheme" | "other-scheme" {
  try {
    return ["http:", "https:", "mailto:"].includes(new URL(address).protocol) ? "openable" : "other-scheme";
  } catch {
    return "no-scheme";
  }
}

/** Web and email addresses: the links a click can open */
export function canOpen(address: string): boolean {
  return addressKind(address) === "openable";
}

/**
 * A link in a Markdown cell.  Hovering shows its address, and a click shows
 * it in full, with buttons to open or copy it, so the link's text can't
 * hide where it goes.  A link never loads in the notebook's window, which
 * would leave the notebook with no way back.  A link to `#id`, such as a
 * footnote's, scrolls to it within the cell.
 */
export function MarkdownLink({ href, children }: { href?: string; children?: ReactNode }) {
  const address = href ?? "";
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const close = useCallback(() => setAnchor(null), []);

  const onClick = (e: React.MouseEvent<HTMLAnchorElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (address.startsWith("#") && address.length > 1) {
      const view = e.currentTarget.closest(".markdown-cell-view");
      const id = decodeURIComponent(address.slice(1));
      view?.querySelector(`[id="${CSS.escape(id)}"]`)?.scrollIntoView({ block: "nearest" });
      return;
    }
    setAnchor(e.currentTarget.getBoundingClientRect());
  };

  return (
    <>
      <a
        href={address}
        title={address}
        className="markdown-link"
        onClick={onClick}
        // A middle click would open the address in a new window
        onAuxClick={(e) => e.preventDefault()}
      >
        {children}
      </a>
      {anchor && <LinkPopover address={address} anchor={anchor} onClose={close} />}
    </>
  );
}

/**
 * A link's full address under it, with Open and Copy.  Escape, a click
 * outside or a scroll closes it.  It sits on the body, outside the cell,
 * and keeps its clicks from the cell, which a double-click would open for
 * editing.
 */
function LinkPopover({ address, anchor, onClose }: { address: string; anchor: DOMRect; onClose: () => void }) {
  const { t } = useLingui();
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: anchor.left, top: anchor.bottom + 4 });
  const [copied, setCopied] = useState(false);
  const kind = addressKind(address);
  const openable = kind === "openable";
  const email = openable && address.toLowerCase().startsWith("mailto:");

  // Under the link, or over it when there's no room below; inside the window
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const { width, height } = el.getBoundingClientRect();
    const below = anchor.bottom + 4;
    const top = below + height <= window.innerHeight ? below : Math.max(0, anchor.top - 4 - height);
    setPos({ left: Math.max(0, Math.min(anchor.left, window.innerWidth - width)), top });
  }, [anchor]);

  useEffect(() => {
    ref.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const scroll = (e: Event) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    document.addEventListener("mousedown", away);
    window.addEventListener("scroll", scroll, true);
    window.addEventListener("blur", onClose);
    return () => {
      document.removeEventListener("mousedown", away);
      window.removeEventListener("scroll", scroll, true);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);

  const copy = () => {
    void navigator.clipboard.writeText(address).then(() => setCopied(true));
  };

  // React passes a portal's events up to the link's parents: keep them here
  const keep = (e: React.SyntheticEvent) => e.stopPropagation();

  return createPortal(
    <div
      ref={ref}
      className="link-popover"
      role="dialog"
      aria-label={t({ message: "Link", comment: "Screen reader name of the box that shows a link's address in a Markdown cell. max-length:24" })}
      style={{ position: "fixed", left: pos.left, top: pos.top }}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Escape") {
          e.preventDefault();
          onClose();
        }
      }}
      onClick={keep}
      onDoubleClick={keep}
      onMouseDown={keep}
      onContextMenu={keep}
    >
      <div className="link-popover-address">
        {address ||
          t({
            message: "This link has no address.",
            comment: "Shown in place of the address when a link in a Markdown cell has none, or one Aximar removed as unsafe",
          })}
      </div>
      {address && kind === "no-scheme" && (
        <p className="link-popover-note">
          {t({
            message: "Add https:// to the start of this address to open it.",
            comment: "Under the address of a link in a Markdown cell that has no scheme, such as example.com/page, so it can't open. https:// stays as it is",
          })}
        </p>
      )}
      {address && kind === "other-scheme" && (
        <p className="link-popover-note">
          {t({
            message: "Aximar opens only addresses that start with https://, http:// or mailto:.",
            comment: "Under the address of a link in a Markdown cell with another scheme, such as file:///notes.txt, which Aximar won't open. https://, http:// and mailto: stay as they are",
          })}
        </p>
      )}
      <div className="link-popover-actions">
        {openable && (
          <Button
            size="sm"
            variant="primary"
            icon={IconExternalLink}
            onClick={() => {
              void openUrl(address);
              onClose();
            }}
          >
            {email
              ? t({
                  message: "Open in mail app",
                  comment: "Button under the address of an email link in a Markdown cell: writes to it in the system's mail app. max-length:24",
                })
              : t({
                  message: "Open in browser",
                  comment: "Button under the address of a web link in a Markdown cell: opens it in the system's web browser. max-length:24",
                })}
          </Button>
        )}
        {address && (
          <Button size="sm" icon={IconCopy} onClick={copy}>
            {copied
              ? t({
                  message: "Address copied",
                  comment: "The Copy address button under a link's address, after it copied the address to the clipboard. max-length:24",
                })
              : t({
                  message: "Copy address",
                  comment: "Button under the address of a link in a Markdown cell: copies the address to the clipboard. max-length:24",
                })}
          </Button>
        )}
      </div>
    </div>,
    document.body,
  );
}

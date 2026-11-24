import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import type { Bounds } from "../grid/adapter";
import { groupMenuItems, headerMenuGroups, type HeaderMenuItem } from "./extensions";
import { viewOptions } from "./viewOptions";
import type { TabApi } from "./store";

/** Plain-text stand-ins for the SF Symbols the menus name (an icon font is not shipped). */
export const SYMBOLS: Record<string, string> = {
  "arrow.up": "↑", "arrow.down": "↓", "rectangle.3.group": "▦", "rectangle.3.group.fill": "▤",
  "rectangle.compress.vertical": "▭", "list.bullet.rectangle": "☰", "arrow.left.and.right": "↔",
  "arrow.left.and.right.square": "⇔", "line.3.horizontal.decrease.circle": "⏷", paintpalette: "◐",
  "arrow.up.left.and.arrow.down.right": "⤢", "arrow.down.right.and.arrow.up.left": "⤡",
};

/** `items`: a menu of its own (the group chip menu) instead of the registered column header menu. */
export interface HeaderMenuState { column: string; anchor: Bounds; items?: HeaderMenuItem[] }

export function HeaderMenu({ menu, tab, onClose }: { menu: HeaderMenuState; tab: TabApi; onClose: () => void }) {
  const [openSub, setOpenSub] = useState<string | null>(null);
  useEffect(() => {
    const close = () => onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", key);
    // Any other interaction that leaves the menu behind closes it: the window losing focus, a file
    // dropped on it, a modal sheet (the wait sheet, a dialog) opening over it.
    window.addEventListener("blur", close);
    window.addEventListener("drop", close);
    const watch = typeof MutationObserver === "undefined" ? null : new MutationObserver((records) => {
      for (const r of records) {
        for (const n of r.addedNodes) {
          if (n instanceof Element && (n.matches('[aria-modal="true"]') || n.querySelector('[aria-modal="true"]'))) return close();
        }
      }
    });
    watch?.observe(document.body, { childList: true, subtree: true });
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", close);
      window.removeEventListener("drop", close);
      watch?.disconnect();
    };
  }, [onClose]);
  useSyncExternalStore(viewOptions.subscribe, viewOptions.get);
  const ctx = { column: menu.column, tab };
  return (
    <ul
      role="menu"
      data-testid="header-menu"
      onPointerDown={(e) => e.stopPropagation()}
      style={{
        position: "fixed", left: menu.anchor.x, top: menu.anchor.y + menu.anchor.height, margin: 0, padding: 4,
        listStyle: "none", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6,
        boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 60, minWidth: 190,
      }}
    >
      {(menu.items ? groupMenuItems(menu.items, ctx) : headerMenuGroups(ctx)).flatMap((group, g) => group.map((item, n) => {
        const enabled = item.enabled?.(ctx) ?? true;
        const children = item.children?.(ctx);
        // The divider goes on the first shown item of every group after the first (G-28).
        const divider = g > 0 && n === 0;
        return (
          <li key={item.id} role="none" style={{ position: "relative", ...(divider ? { borderTop: "1px solid var(--border)", marginTop: 4, paddingTop: 4 } : {}) }}>
            {item.icon ? <span aria-hidden data-icon={item.icon} style={{ position: "absolute", left: 10, opacity: 0.7, pointerEvents: "none" }}>{SYMBOLS[item.icon] ?? "•"}</span> : null}
            {item.submenu ? <span aria-hidden style={{ position: "absolute", right: 10, pointerEvents: "none" }}>▸</span> : null}
            <button
              role="menuitem"
              data-testid={`menu-${item.id}`}
              disabled={!enabled}
              onClick={() => {
                if (children) {
                  setOpenSub(openSub === item.id ? null : item.id);
                  return;
                }
                item.run(ctx);
                onClose();
              }}
              style={{ all: "unset", display: "block", width: "100%", padding: "4px 26px", boxSizing: "border-box", cursor: enabled ? "pointer" : "default", opacity: enabled ? 1 : 0.4 }}
            >
              {item.label(ctx)}
            </button>
            {children && openSub === item.id ? (
              <SubmenuList testId={`submenu-${item.id}`} minWidth={150}>
                <SubItems items={children} ctx={ctx} onClose={onClose} />
              </SubmenuList>
            ) : null}
          </li>
        );
      }))}
    </ul>
  );
}

/** A submenu list. It opens beside its parent entry, to the right; when that would leave the window it
 * opens to the left instead, and a list that runs past the bottom edge moves up by the overflow. */
function SubmenuList({ testId, minWidth, children }: { testId: string; minWidth: number; children: ReactNode }) {
  const ref = useRef<HTMLUListElement | null>(null);
  const [place, setPlace] = useState({ flip: false, up: 0 });
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const flip = r.right > window.innerWidth;
    const up = Math.max(0, r.bottom - window.innerHeight);
    if (flip || up > 0) setPlace({ flip, up });
  }, []);
  return (
    <ul
      ref={ref}
      role="menu"
      data-testid={testId}
      style={{
        position: "absolute", ...(place.flip ? { right: "100%" } : { left: "100%" }), top: -4 - place.up, margin: 0, padding: 4,
        listStyle: "none", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6,
        boxShadow: "0 6px 20px rgba(0,0,0,.25)", minWidth,
      }}
    >
      {children}
    </ul>
  );
}

/** The entries of a submenu. An entry that has children of its own (Conditional Formatting ▸ Highlight
 * Cell Rules ▸) opens them beside it on a click; any other entry runs and closes the menu. */
function SubItems({ items, ctx, onClose }: { items: HeaderMenuItem[]; ctx: { column: string; tab: TabApi }; onClose: () => void }) {
  const [open, setOpen] = useState<string | null>(null);
  return (
    <>
      {items.map((c) => {
        const nested = c.children?.(ctx);
        return (
          <li key={c.id} role="none" style={{ position: "relative" }}>
            {c.glyph ? <span aria-hidden data-glyph={c.glyph} style={{ position: "absolute", left: 4, opacity: 0.7, pointerEvents: "none" }}>{c.glyph}</span> : null}
            {c.icon ? <span aria-hidden data-icon={c.icon} style={{ position: "absolute", left: 4, opacity: 0.7, pointerEvents: "none" }}>{SYMBOLS[c.icon] ?? "•"}</span> : null}
            {nested ? <span aria-hidden style={{ position: "absolute", right: 8, pointerEvents: "none" }}>▸</span> : null}
            <button
              role="menuitem"
              data-testid={`menu-${c.id}`}
              disabled={!(c.enabled?.(ctx) ?? true)}
              onClick={() => {
                if (nested) {
                  setOpen(open === c.id ? null : c.id);
                  return;
                }
                c.run(ctx);
                onClose();
              }}
              style={{ all: "unset", display: "block", width: "100%", padding: c.glyph || c.icon ? "4px 14px 4px 30px" : "4px 14px", boxSizing: "border-box", cursor: "pointer" }}
            >
              {c.label(ctx)}
            </button>
            {nested && open === c.id ? (
              <SubmenuList testId={`submenu-${c.id}`} minWidth={190}>
                <SubItems items={nested} ctx={ctx} onClose={onClose} />
              </SubmenuList>
            ) : null}
          </li>
        );
      })}
    </>
  );
}

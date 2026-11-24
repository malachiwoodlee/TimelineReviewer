// The group panel above the grid (R-01, R-02, R-07, R-09): the empty-panel text, a chip per group level
// (`Column ▲` or `Column ▼`) laid out as a staircase joined by elbow connectors, a drop target for headers
// dragged out of the grid, chips that reorder or ungroup by drag, and the chip context menu.

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { HeaderMenu, type HeaderMenuState } from "../HeaderMenu";
import type { TabApi, TabState } from "../store";
import { chipMenuFor } from "../chipMenuItems";
import { viewOptions } from "../viewOptions";
import { NO_SELECT_CSS, NO_SELECT_STYLE, clearSelection } from "../noSelect";
import { headerDrag } from "./dragChannel";
import {
  CHIP_HEIGHT, CHIP_PADDING, EMPTY_PANEL_TEXT, MAX_CHIP_WIDTH, PANEL_PAD, STEP_Y, chipBoxes, connectorPath, dropIndex, groupDirection, panelHeight, truncateToWidth,
} from "./groupModel";

export { EMPTY_PANEL_TEXT };

let measureCtx: CanvasRenderingContext2D | null | undefined;
function measureText(s: string): number {
  if (measureCtx === undefined) {
    try {
      measureCtx = typeof document !== "undefined" ? document.createElement("canvas").getContext("2d") : null;
      if (measureCtx) measureCtx.font = "13px system-ui";
    } catch {
      measureCtx = null;
    }
  }
  return measureCtx && measureCtx.measureText("x").width > 0 ? measureCtx.measureText(s).width : s.length * 7;
}

const STYLE = `
.group-chip{position:absolute;box-sizing:border-box;display:flex;align-items:center;gap:4px;height:${CHIP_HEIGHT}px;padding:0 ${CHIP_PADDING}px;
  border:1px solid var(--border);border-radius:3px;background:var(--bg);color:var(--fg);font:13px system-ui;white-space:nowrap;cursor:default;${NO_SELECT_CSS};touch-action:none}
.group-chip:hover{outline:1px solid var(--accent);outline-offset:0}
.group-chip[data-dragging="true"]{opacity:.5}
`;

/** `field`'s chip text without its arrow, cut to the chip's maximum width. */
export function chipLabel(field: string, measure: (s: string) => number = measureText): string {
  return truncateToWidth(field, MAX_CHIP_WIDTH - 2 * CHIP_PADDING - 14, measure);
}

export function GroupPanel({ tab, state }: { tab: TabApi; state: TabState }) {
  const shown = useSyncExternalStore(viewOptions.subscribe, () => viewOptions.get().groupBox);
  const panel = useRef<HTMLDivElement | null>(null);
  const groups = state.view.groups;
  const sort = state.view.sort;
  const boxes = useMemo(() => chipBoxes(groups.length), [groups.length]);
  const [menu, setMenu] = useState<HeaderMenuState | null>(null);
  /** Where a dragged header or chip would land: the level index, or null while the pointer is away. */
  const [drop, setDrop] = useState<number | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);

  const insideAt = (clientX: number, clientY: number): { y: number } | null => {
    const el = panel.current;
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom ? { y: clientY - r.top } : null;
  };

  // A header dragged out of the grid: show the landing level while over the panel; group on release.
  useEffect(
    () =>
      headerDrag.subscribe((e) => {
        if (e.tabId !== tab.id) return;
        const at = insideAt(e.clientX, e.clientY);
        if (e.phase === "cancel" || !at) return setDrop(null);
        const index = dropIndex(at.y, groups.length);
        if (e.phase === "move") return setDrop(index);
        setDrop(null);
        void tab.dispatchView({ type: "group.add", field: e.field, index });
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [tab, groups.length],
  );

  if (!shown) return null;

  // A chip dragged inside the panel reorders the levels; dragged out of it, it ungroups.
  const startChipDrag = (field: string) => (down: React.PointerEvent) => {
    if (down.button !== 0) return;
    // No selection may start on this press (the chip is not text, and nothing here takes focus).
    down.preventDefault();
    clearSelection();
    const x0 = down.clientX;
    const y0 = down.clientY;
    let moved = false;
    const landing = (e: PointerEvent): number | null => {
      const at = insideAt(e.clientX, e.clientY);
      if (!at) return null;
      let n = 0;
      groups.forEach((g, i) => {
        if (g !== field && boxes[i]!.y + CHIP_HEIGHT / 2 < at.y) n++;
      });
      return n;
    };
    const move = (e: PointerEvent) => {
      if (!moved && Math.hypot(e.clientX - x0, e.clientY - y0) <= 4) return;
      moved = true;
      setDragging(field);
      setDrop(landing(e));
    };
    const up = (e: PointerEvent) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      clearSelection();
      setDragging(null);
      setDrop(null);
      if (!moved) {
        void tab.dispatchView({ type: "group.sortToggle", field });
        return;
      }
      const to = landing(e);
      if (to === null) void tab.dispatchView({ type: "group.remove", field });
      else if (to !== groups.indexOf(field)) void tab.dispatchView({ type: "group.move", field, index: to });
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  return (
    <div
      ref={panel}
      data-testid="group-panel"
      style={{
        position: "relative", flex: "none", height: panelHeight(groups.length), borderBottom: "1px solid var(--border)",
        background: "var(--chrome)", font: "13px system-ui", boxSizing: "border-box", overflow: "hidden", ...NO_SELECT_STYLE,
      }}
    >
      <style>{STYLE}</style>
      {groups.length === 0 ? (
        <span data-testid="group-panel-empty" style={{ position: "absolute", left: PANEL_PAD + 4, top: PANEL_PAD, lineHeight: `${CHIP_HEIGHT}px`, opacity: 0.6 }}>
          {EMPTY_PANEL_TEXT}
        </span>
      ) : (
        <>
          <svg width="100%" height={panelHeight(groups.length)} style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none" }}>
            {groups.slice(1).map((_, k) => (
              <path key={k} d={connectorPath(k + 1)} fill="none" stroke="currentColor" strokeOpacity={0.45} />
            ))}
          </svg>
          {groups.map((field, i) => {
            const dir = groupDirection(sort, field);
            return (
              <div
                key={field}
                className="group-chip"
                data-testid={`group-chip-${field}`}
                data-dragging={dragging === field}
                title={field}
                style={{ left: boxes[i]!.x, top: boxes[i]!.y }}
                onPointerDown={startChipDrag(field)}
                onMouseDown={(e) => e.preventDefault()}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setMenu({ column: field, anchor: { x: e.clientX, y: e.clientY, width: 0, height: 0 }, items: chipMenuFor({ column: field, tab }) });
                }}
              >
                <span>{chipLabel(field)}</span>
                <span aria-hidden>{dir === "ascending" ? "▲" : "▼"}</span>
              </div>
            );
          })}
        </>
      )}
      {drop !== null ? (
        <div
          data-testid="group-drop-line"
          style={{ position: "absolute", left: PANEL_PAD, right: PANEL_PAD, top: PANEL_PAD + drop * STEP_Y - 2, height: 2, background: "var(--accent)", pointerEvents: "none" }}
        />
      ) : null}
      {menu ? <HeaderMenu menu={menu} tab={tab} onClose={() => setMenu(null)} /> : null}
    </div>
  );
}

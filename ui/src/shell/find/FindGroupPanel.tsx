// The Find across files window's group panel (S-07): the same empty text, chips, and staircase as the main
// window's panel (R-01), with the results table's header cells as drag sources. Headers and chips use the
// browser's drag and drop here, since the table is HTML; a chip dropped outside the panel ungroups.

import { useRef, useState } from "react";
import {
  CHIP_HEIGHT, CHIP_PADDING, EMPTY_PANEL_TEXT, PANEL_PAD, STEP_Y, addGroup, chipBoxes, connectorPath, dropIndex, panelHeight, removeGroup,
} from "../group/groupModel";
import { NO_SELECT_STYLE, clearSelection } from "../noSelect";
import { FIND_COLUMNS, type FindColumn } from "./findResults";

/** The drag payload type: a column id from a header cell or a chip. */
export const FIND_DRAG_TYPE = "application/x-find-column";

const titleOf = (id: FindColumn): string => FIND_COLUMNS.find((c) => c.id === id)?.title ?? id;

export function FindGroupPanel({ groups, onChange }: { groups: FindColumn[]; onChange: (g: FindColumn[]) => void }) {
  const panel = useRef<HTMLDivElement | null>(null);
  const [drop, setDrop] = useState<number | null>(null);
  const boxes = chipBoxes(groups.length);

  const landing = (clientY: number, field: FindColumn): number => {
    const top = panel.current?.getBoundingClientRect().top ?? 0;
    const y = clientY - top;
    let n = 0;
    groups.forEach((g, i) => {
      if (g !== field && boxes[i]!.y + CHIP_HEIGHT / 2 < y) n++;
    });
    return groups.includes(field) ? n : dropIndex(y, groups.length);
  };

  return (
    <div
      ref={panel}
      data-testid="find-group-panel"
      style={{ position: "relative", flex: "none", height: panelHeight(groups.length), borderBottom: "1px solid var(--border)", background: "var(--chrome)", boxSizing: "border-box", overflow: "hidden", ...NO_SELECT_STYLE }}
      onDragOver={(e) => {
        if (!e.dataTransfer.types.includes(FIND_DRAG_TYPE)) return;
        e.preventDefault();
        const field = e.dataTransfer.getData(FIND_DRAG_TYPE) as FindColumn;
        setDrop(landing(e.clientY, field));
      }}
      onDragLeave={() => setDrop(null)}
      onDrop={(e) => {
        const field = e.dataTransfer.getData(FIND_DRAG_TYPE) as FindColumn;
        setDrop(null);
        if (!field || !FIND_COLUMNS.some((c) => c.id === field)) return;
        e.preventDefault();
        onChange(addGroup(groups, field, landing(e.clientY, field)));
      }}
    >
      {groups.length === 0 ? (
        <span data-testid="find-group-empty" style={{ position: "absolute", left: PANEL_PAD + 4, top: PANEL_PAD, lineHeight: `${CHIP_HEIGHT}px`, opacity: 0.6 }}>
          {EMPTY_PANEL_TEXT}
        </span>
      ) : (
        <>
          <svg width="100%" height={panelHeight(groups.length)} style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none" }}>
            {groups.slice(1).map((_, k) => (
              <path key={k} d={connectorPath(k + 1)} fill="none" stroke="currentColor" strokeOpacity={0.45} />
            ))}
          </svg>
          {groups.map((id, i) => (
            <div
              key={id}
              data-testid={`find-group-chip-${id}`}
              draggable
              onDragStart={(e) => {
                // No preventDefault: that would cancel the native drag.
                clearSelection();
                e.dataTransfer.setData(FIND_DRAG_TYPE, id);
                e.dataTransfer.effectAllowed = "move";
              }}
              // Released over nothing that takes it: the chip leaves the panel.
              onDragEnd={(e) => {
                clearSelection();
                if (e.dataTransfer.dropEffect === "none") onChange(removeGroup(groups, id));
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                onChange(removeGroup(groups, id)); // UnGroup
              }}
              style={{
                position: "absolute", left: boxes[i]!.x, top: boxes[i]!.y, height: CHIP_HEIGHT, padding: `0 ${CHIP_PADDING}px`, boxSizing: "border-box",
                display: "flex", alignItems: "center", border: "1px solid var(--border)", borderRadius: 3, background: "var(--bg)", whiteSpace: "nowrap", cursor: "default", ...NO_SELECT_STYLE,
              }}
            >
              {titleOf(id)}
            </div>
          ))}
        </>
      )}
      {drop !== null ? (
        <div data-testid="find-group-drop-line" style={{ position: "absolute", left: PANEL_PAD, right: PANEL_PAD, top: PANEL_PAD + drop * STEP_Y - 2, height: 2, background: "var(--accent)", pointerEvents: "none" }} />
      ) : null}
    </div>
  );
}

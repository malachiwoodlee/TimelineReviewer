// The predefined appearances of the Highlight Cell Rules dialogs, in the order the dialog lists them
// (C-13). Every one draws in its own font (Tahoma 8.25 pt), which replaces the grid font on the cells it
// formats (C-05); "Bold Text" is that font in bold with the default colors.
//
// Colors other than Bold Text come from Excel-style defaults until each appearance is sampled from
// the original; only the names, order, and fonts are fixed.

import type { Appearance } from "../../ipc/types";

export interface Predefined { name: string; appearance: Appearance }

const TAHOMA = { family: "Tahoma", sizeCentipoints: 825 };

function make(name: string, o: { background?: string; text?: string; bold?: boolean; italic?: boolean; strikeout?: boolean }): Predefined {
  const bold = o.bold === true;
  const extra = o.italic === true || o.strikeout === true;
  return {
    name,
    appearance: {
      background: o.background ?? null,
      text: o.text ?? null,
      bold,
      // A bold-only appearance keeps the layout's default font; any other style names its font.
      font: bold && !extra && !o.background && !o.text
        ? null
        : { ...TAHOMA, italic: o.italic === true, strikeout: o.strikeout === true, underline: false },
    },
  };
}

export const PREDEFINED: readonly Predefined[] = [
  make("Bold Text", { bold: true }),
  make("Green Bold Text", { bold: true, text: "#006100" }),
  make("Green Fill", { background: "#C6EFCE" }),
  make("Green Fill with Green Text", { background: "#C6EFCE", text: "#006100" }),
  make("Green Text", { text: "#006100" }),
  make("Italic Text", { italic: true }),
  make("Red Bold Text", { bold: true, text: "#9C0006" }),
  make("Red Fill", { background: "#FFC7CE" }),
  make("Red Fill with Red Text", { background: "#FFC7CE", text: "#9C0006" }),
  make("Red Text", { text: "#9C0006" }),
  make("Strikeout Text", { strikeout: true }),
  make("Yellow Fill with Yellow Text", { background: "#FFEB9C", text: "#9C5700" }),
];

export const DEFAULT_APPEARANCE = "Bold Text";
export const appearanceOf = (name: string): Appearance => (PREDEFINED.find((p) => p.name === name) ?? PREDEFINED[0]!).appearance;

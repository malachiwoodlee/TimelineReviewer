// M19 app shell: Help ▸ Quick help (A-05, A-13), About with Acknowledgements (A-14), View ▸ Plugins (A-06).
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { auxWindowKind } from "../../src/details/auxHost";
import type { AuxHost } from "../../src/details/auxHost";
import { HelpHost, helpUi } from "../../src/shell/help";
import { AboutDialog, ABOUT_AFFILIATION, ABOUT_COPYRIGHT, productLine } from "../../src/shell/help/AboutDialog";
import { PluginsDialog } from "../../src/shell/help/PluginsDialog";
import { QuickHelpWindow } from "../../src/shell/help/QuickHelpWindow";
import { QUICK_HELP_TEXT, QUICK_HELP_TITLE } from "../../src/shell/help/quickHelp";
import { readFileSync } from "node:fs";
import type { HelpServices, PluginRow } from "../../src/shell/help/api";

afterEach(() => { cleanup(); helpUi.close(); });

const NOTICES: Record<string, string> = {
  LICENSE: "MIT License\nCopyright (c) 2026 Malachi Woodlee",
  "THIRD-PARTY-NOTICES.md": "# Third-party notices",
  "third-party/LICENSE-TimelineExplorer.txt": "Timeline Explorer MIT text",
  "third-party/LICENSE-TLEFilePlugins.txt": "TLEFilePlugins MIT text",
  "Layouts/LICENSE-TLEFilePlugins.txt": "TLEFilePlugins MIT text (layouts)",
};
const PLUGINS: PluginRow[] = [
  { name: "Activity", author: "Eric Zimmerman", guid: "guid-1", description: "CSV generated from WxTCmd for Activity" },
  { name: "Boot", author: "Other Author", guid: "guid-2", description: "CSV generated from EvtxECmd" },
];

function services(over: Partial<HelpServices> = {}): HelpServices {
  return {
    version: async () => "0.1.0",
    plugins: async () => PLUGINS,
    noticeNames: async () => Object.keys(NOTICES),
    noticeText: async (n) => NOTICES[n] ?? "",
    openToolsPage: async () => {},
    ...over,
  };
}

/** The original's help resource text, when TLE_QUICKHELP_REFERENCE names a local copy of it. */
const QUICKHELP_REFERENCE = process.env.TLE_QUICKHELP_REFERENCE;

/** TLE's own text, read from that file, with the same line breaks as the editor shows. */
function tleQuickHelp(): string {
  const raw = readFileSync(QUICKHELP_REFERENCE as string, "utf8");
  const from = raw.indexOf("Timeline Explorer can open");
  const to = raw.indexOf("and so on.", from) + "and so on.".length;
  return raw.slice(from, to).replace(/\r\n/g, "\n");
}

describe("Quick help (A-13)", () => {
  it.skipIf(!QUICKHELP_REFERENCE)("is TLE's text line for line, with only the Control keys changed", () => {
    const mapped = tleQuickHelp()
      .replace("CTRL-SHIFT-A:", "⇧⌘A:")
      .replace("CTRL-Left |", "⌘← |")
      .replace("CTRL-Right |", "⌘→ |")
      .replace("CTRL-Up:", "⌘↑:")
      .replace("CTRL-Down:", "⌘↓:")
      .replace(/CTRL-([TNDC]):/g, "⌘$1:");
    expect(mapped).not.toMatch(/CTRL/i);
    expect(QUICK_HELP_TEXT).toBe(mapped);
    // No heading the original does not have, and its blank lines stay.
    expect(QUICK_HELP_TEXT).not.toContain("Tagging\n");
    expect(QUICK_HELP_TEXT).toContain("⌘N: Select the next tagged row (loops around when at the last tagged row)\n\n⌘D:");
    expect(QUICK_HELP_TEXT).toContain("All times are assumed to be UTC!!!");
  });

  it("is titled Quick Help, as TLE's form is", () => {
    expect(QUICK_HELP_TITLE).toBe("Quick Help");
  });

  it("shows the text and copies the selection through the menu", () => {
    let copy: () => void = () => {};
    const written: string[] = [];
    const host: Pick<AuxHost, "onCopy" | "writeClipboard"> = {
      onCopy: (fn) => { copy = fn; return () => {}; },
      writeClipboard: async (t) => { written.push(t); },
    };
    render(<QuickHelpWindow host={host} />);
    expect(screen.getByTestId("quick-help-text").textContent).toBe(QUICK_HELP_TEXT);
    expect(document.title).toBe("Quick Help");
    const range = document.createRange();
    range.selectNodeContents(screen.getByTestId("quick-help-text"));
    window.getSelection()!.removeAllRanges();
    window.getSelection()!.addRange(range);
    copy();
    expect(written).toEqual([QUICK_HELP_TEXT]);
    window.getSelection()!.removeAllRanges();
    copy();
    expect(written).toHaveLength(1);
  });

  it("is its own window: the page kind is quickhelp", () => {
    expect(auxWindowKind("?window=quickhelp")).toBe("quickhelp");
    expect(auxWindowKind("")).toBeNull();
  });
});

describe("About (A-14) and Acknowledgements", () => {
  it("shows the product line, copyright, and affiliation", async () => {
    render(<AboutDialog onClose={() => {}} services={services()} />);
    expect(screen.getByRole("dialog", { name: "About TimelineReviewer" })).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("about-product").textContent).toBe(productLine("0.1.0")));
    expect(productLine("0.1.0")).toBe("TimelineReviewer v0.1.0: a macOS implementation of Eric Zimmerman's Timeline Explorer.");
    expect(screen.getByTestId("about-copyright").textContent).toBe(ABOUT_COPYRIGHT);
    expect(ABOUT_COPYRIGHT).toBe("© 2026 Malachi Woodlee. MIT License.");
    expect(screen.getByTestId("about-affiliation").textContent).toBe(ABOUT_AFFILIATION);
  });

  it("opens the tools page and the acknowledgements, which list every notice and show the chosen one", async () => {
    const openToolsPage = vi.fn(async () => {});
    const onClose = vi.fn();
    render(<AboutDialog onClose={onClose} services={services({ openToolsPage })} />);
    fireEvent.click(screen.getByTestId("about-tools-link"));
    expect(openToolsPage).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("about-acknowledgements"));
    for (const n of Object.keys(NOTICES)) await screen.findByTestId(`notice-${n}`);
    // The first notice is shown at once; choosing another swaps the text.
    await waitFor(() => expect(screen.getByTestId("notice-text").textContent).toContain("MIT License"));
    fireEvent.click(screen.getByTestId("notice-third-party/LICENSE-TimelineExplorer.txt"));
    await waitFor(() => expect(screen.getByTestId("notice-text").textContent).toBe("Timeline Explorer MIT text"));
    fireEvent.click(screen.getByTestId("notice-Layouts/LICENSE-TLEFilePlugins.txt"));
    await waitFor(() => expect(screen.getByTestId("notice-text").textContent).toBe("TLEFilePlugins MIT text (layouts)"));
    fireEvent.click(screen.getByTestId("acknowledgements-back"));
    expect(screen.getByTestId("about")).toBeTruthy();
    fireEvent.keyDown(screen.getByTestId("about"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("says why a notice could not be read instead of showing nothing", async () => {
    render(<AboutDialog onClose={() => {}} services={services({ noticeText: async () => { throw "Could not read LICENSE: gone"; } })} />);
    fireEvent.click(screen.getByTestId("about-acknowledgements"));
    await waitFor(() => expect(screen.getByTestId("notice-text").textContent).toBe("Could not read LICENSE: gone"));
  });

  it("the host mounts About and Plugins from the menu state", async () => {
    render(<HelpHost />);
    expect(screen.queryByTestId("about")).toBeNull();
    act(() => helpUi.open("about"));
    expect(screen.getByTestId("about")).toBeTruthy();
    act(() => helpUi.open("plugins"));
    expect(screen.getByTestId("plugins")).toBeTruthy();
    act(() => helpUi.close());
    expect(screen.queryByTestId("plugins")).toBeNull();
  });
});

describe("Plugins (A-06)", () => {
  it("counts the plugins and fills the four fields for the selected one", async () => {
    render(<PluginsDialog onClose={() => {}} services={services()} />);
    await waitFor(() => expect(screen.getByTestId("plugins-header").textContent).toBe("Plugins loaded: 2"));
    const val = (id: string) => (screen.getByTestId(id) as HTMLInputElement | HTMLTextAreaElement).value;
    expect(val("plugin-name")).toBe("Activity");
    expect(val("plugin-author")).toBe("Eric Zimmerman");
    expect(val("plugin-guid")).toBe("guid-1");
    expect(val("plugin-description")).toBe("CSV generated from WxTCmd for Activity");
    fireEvent.click(screen.getByTestId("plugin-row-1"));
    expect(val("plugin-name")).toBe("Boot");
    expect(val("plugin-author")).toBe("Other Author");
    expect(val("plugin-guid")).toBe("guid-2");
    expect(val("plugin-description")).toBe("CSV generated from EvtxECmd");
  });
});

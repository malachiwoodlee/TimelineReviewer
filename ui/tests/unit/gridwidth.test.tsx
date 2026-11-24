// The grid is as wide as its host. The host is a flex:1 box beside the side pane, so it already
// excludes the pane; the grid takes no further width off.
import { act, cleanup, render, screen } from "@testing-library/react";
import { forwardRef } from "react";
import { afterEach, describe, expect, it } from "vitest";
import type { GridAdapterProps, GridComponent, GridHandle } from "../../src/grid/adapter";
import { MockBackend } from "../../src/backend/mock";
import { App } from "../../src/shell/App";
import { setMeasure } from "../../src/shell/store";
import { FakeGrid, tick, waitFor } from "./helpers";

let seen = 0;
const WidthGrid: GridComponent = forwardRef<GridHandle, GridAdapterProps>(function WidthGrid(p, ref) {
  seen = p.width;
  return <FakeGrid ref={ref} {...p} />;
});

const proto = HTMLElement.prototype;
const clientWidth = Object.getOwnPropertyDescriptor(proto, "clientWidth");

afterEach(() => {
  cleanup();
  setMeasure(null);
  if (clientWidth) Object.defineProperty(proto, "clientWidth", clientWidth);
  else delete (proto as unknown as Record<string, unknown>).clientWidth;
});

describe("grid width beside a side pane", () => {
  it("passes the host's width unchanged while the Column Chooser pane is open", async () => {
    setMeasure((t) => t.length * 7);
    Object.defineProperty(proto, "clientWidth", { configurable: true, get: () => 900 });
    render(<App backend={new MockBackend()} Grid={WidthGrid} />);
    const tle = (window as unknown as { __tle: { open(p: string): Promise<string>; store: { activeTab: { id: string }; togglePane(id: string): void } } }).__tle;
    await act(async () => {
      tle.open("mock:100");
      await waitFor(() => !!screen.queryByTestId("fake-grid"));
      await tick(30);
    });
    expect(seen).toBe(900);
    await act(async () => { tle.store.togglePane("columnChooser"); await tick(30); });
    expect(screen.queryByTestId("side-pane-host")).not.toBeNull();
    expect(seen).toBe(900);
  });
});

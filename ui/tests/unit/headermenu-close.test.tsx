// The column header menu closes on any interaction outside it: a file drop, the window losing focus,
// a modal sheet opening, a tab change.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import { App } from "../../src/shell/App";
import { registerBuiltinHeaderMenu } from "../../src/shell/headerMenuItems";
import type { AppStore } from "../../src/shell/store";
import { FakeGrid, openStore, tick, waitFor } from "./helpers";
import { HeaderMenu } from "../../src/shell/HeaderMenu";

afterEach(() => cleanup());

const anchor = { x: 0, y: 0, width: 10, height: 10 };

describe("header menu closes on outside interaction", () => {
  async function shown() {
    registerBuiltinHeaderMenu();
    const { store, id } = await openStore(50);
    let closed = 0;
    render(<HeaderMenu menu={{ column: "FileName", anchor }} tab={store.tab(id)} onClose={() => { closed++; }} />);
    return { closes: () => closed };
  }

  it("a file dropped on the window", async () => {
    const m = await shown();
    fireEvent.drop(window);
    expect(m.closes()).toBeGreaterThan(0);
  });

  it("the window losing focus", async () => {
    const m = await shown();
    fireEvent.blur(window);
    expect(m.closes()).toBeGreaterThan(0);
  });

  it("a modal sheet opening over it", async () => {
    const m = await shown();
    expect(m.closes()).toBe(0);
    await act(async () => {
      const sheet = document.createElement("div");
      sheet.setAttribute("aria-modal", "true");
      document.body.appendChild(sheet);
      await tick(5);
      sheet.remove();
    });
    expect(m.closes()).toBeGreaterThan(0);
  });
});

describe("header menu in the app", () => {
  it("closes when the active tab changes", async () => {
    render(<App backend={new MockBackend()} Grid={FakeGrid} />);
    const store = (window as unknown as { __tle: { store: AppStore; open(p: string): Promise<string> } }).__tle;
    await act(async () => {
      await store.open("mock:100");
      await store.open("mock:200");
      await waitFor(() => !!screen.queryByTestId("fake-grid"));
      await tick(20);
    });
    await act(async () => { fireEvent.click(screen.getAllByText("v")[1]!); await tick(5); });
    expect(screen.queryByTestId("header-menu")).not.toBeNull();
    await act(async () => { store.store.activate(store.store.getSnapshot().tabs[0]!.id); await tick(10); });
    expect(screen.queryByTestId("header-menu")).toBeNull();
  });
});

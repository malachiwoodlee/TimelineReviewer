// Menu and native events are delivered per window: an event sent to one window's label must not reach
// another window's handler. The mock models Tauri's routing at the API boundary: a webview-window
// listener hears broadcasts and events sent to its own label; a global `listen()` (target any) hears all.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Cb = (e: { payload: unknown }) => void;
const bus = vi.hoisted(() => {
  const listeners: { name: string; label: string | "any"; cb: (e: { payload: unknown }) => void }[] = [];
  return {
    current: "main",
    listeners,
    /** `to` is a window label, or null for a broadcast. */
    emit(name: string, payload: unknown, to: string | null) {
      for (const l of [...listeners]) {
        if (l.name !== name) continue;
        if (to === null || l.label === "any" || l.label === to) l.cb({ payload });
      }
    },
  };
});

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => {
    const label = bus.current;
    return {
      label,
      listen: async (name: string, cb: Cb) => {
        const l = { name, label, cb };
        bus.listeners.push(l);
        return () => { bus.listeners.splice(bus.listeners.indexOf(l), 1); };
      },
    };
  },
}));

import { subscribeNativeMenu } from "../../src/shell/nativeMenu";
import { subscribeFilesOpened } from "../../src/shell/nativeEvents";
import { subscribeFindOpenResult } from "../../src/shell/find/openResult";
import { tauriAuxHost } from "../../src/details/auxHost";

const menu = (id: string) => ({ event: "menu", id });

beforeEach(() => {
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
});
afterEach(() => {
  bus.listeners.length = 0;
  bus.current = "main";
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
});

const flush = () => new Promise((r) => setTimeout(r, 0));

describe("per-window event delivery", () => {
  it("a menu event sent to the cell window does not reach the main window's menu handler", async () => {
    const main = vi.fn();
    bus.current = "main";
    const off1 = subscribeNativeMenu(main);
    await off1.registered;
    const cell = vi.fn();
    bus.current = "cell";
    const copyOff = tauriAuxHost.onCopy(cell);
    await flush();

    bus.emit("native-event", menu("edit.copy"), "cell");
    expect(cell).toHaveBeenCalledTimes(1);
    expect(main).not.toHaveBeenCalled();

    bus.emit("native-event", menu("edit.copy"), "main");
    expect(main).toHaveBeenCalledWith("edit.copy");
    expect(cell).toHaveBeenCalledTimes(1);
    copyOff();
    off1();
  });

  it("a broadcast reaches every window, and unsubscribing stops delivery", async () => {
    const a = vi.fn();
    bus.current = "main";
    const offA = subscribeNativeMenu(a);
    await offA.registered;
    const b = vi.fn();
    bus.current = "details";
    const offB = tauriAuxHost.onCopy(b);
    await flush();
    bus.emit("native-event", menu("edit.copy"), null);
    expect(a).toHaveBeenCalledTimes(1);
    expect(b).toHaveBeenCalledTimes(1);
    offB();
    await flush();
    bus.emit("native-event", menu("edit.copy"), null);
    expect(b).toHaveBeenCalledTimes(1);
    offA();
  });

  it("files-opened, find-open-result and details-update stay with their own window", async () => {
    const files = vi.fn();
    const find = vi.fn();
    const upd = vi.fn();
    bus.current = "main";
    const o1 = subscribeFilesOpened(files);
    const o2 = subscribeFindOpenResult(find);
    await o1.registered;
    await o2.registered;
    bus.current = "details";
    const o3 = tauriAuxHost.onDetailsUpdate(upd);
    await flush();

    bus.emit("native-event", { event: "filesOpened", paths: ["/a"], sessions: [] }, "main");
    bus.emit("find-open-result", { fileId: 1, term: "x" }, "main");
    bus.emit("details-update", { title: "t", values: {} }, "details");
    expect(files).toHaveBeenCalledWith(["/a"], []);
    expect(find).toHaveBeenCalledWith({ fileId: 1, term: "x" });
    expect(upd).toHaveBeenCalledTimes(1);

    bus.emit("details-update", { title: "t", values: {} }, "main");
    bus.emit("find-open-result", { fileId: 2, term: "y" }, "details");
    expect(upd).toHaveBeenCalledTimes(1);
    expect(find).toHaveBeenCalledTimes(1);
    o1(); o2(); o3();
  });
});

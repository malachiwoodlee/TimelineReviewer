// The Settings window (⌘,): the app-only settings. TLE's own settings stay in the Tools menu. A
// change applies in memory at once and reaches the file at exit, with TLE_settings.xml (SPEC 3.9).
// ⌘C copies the selected text through the menu; ⌘W closes the window from Rust.

import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { AUX_STYLE, selectedText, type AuxHost } from "../details/auxHost";

export interface AppSettingsView { storeMemoryLimitMib: number; minimum: number }

/** What the window asks of Rust. Tests pass their own. */
export interface SettingsHost {
  get(): Promise<AppSettingsView>;
  /** Applies the floor and answers with what was kept. */
  set(s: AppSettingsView): Promise<AppSettingsView>;
}

export const tauriSettingsHost: SettingsHost = {
  get: () => invoke<AppSettingsView>("get_app_settings"),
  set: (settings) => invoke<AppSettingsView>("set_app_settings", { settings }),
};

export const SETTINGS_TITLE = "Settings";

export function SettingsWindow({ host, aux }: { host: SettingsHost; aux: Pick<AuxHost, "onCopy" | "writeClipboard"> }) {
  const [s, setS] = useState<AppSettingsView | null>(null);
  const [text, setText] = useState("");
  useEffect(() => {
    document.title = SETTINGS_TITLE;
    void host.get().then((v) => { setS(v); setText(String(v.storeMemoryLimitMib)); }).catch(() => {});
  }, [host]);
  useEffect(
    () => aux.onCopy(() => { const t = selectedText(); if (t) void aux.writeClipboard(t); }),
    [aux],
  );
  if (!s) return null;
  const commit = () => {
    const n = Math.floor(Number(text));
    if (!Number.isFinite(n) || n === s.storeMemoryLimitMib) { setText(String(s.storeMemoryLimitMib)); return; }
    void host.set({ ...s, storeMemoryLimitMib: n }).then((kept) => { setS(kept); setText(String(kept.storeMemoryLimitMib)); }).catch(() => {});
  };
  return (
    <main data-testid="settings-window" style={{ padding: "16px 20px", boxSizing: "border-box", height: "100%" }}>
      <style>{AUX_STYLE}</style>
      <label style={{ display: "flex", gap: 8, alignItems: "center" }}>
        Store memory limit (MiB)
        <input
          data-testid="settings-memory" type="number" min={s.minimum} step={64} value={text}
          onChange={(e) => setText(e.target.value)} onBlur={commit}
          onKeyDown={(e) => { if (e.key === "Enter") commit(); }}
          style={{ width: 110 }}
        />
      </label>
      <p style={{ margin: "10px 0 0", opacity: 0.75 }} data-testid="settings-note">
        Takes effect the next time the app starts. The smallest value is {s.minimum}.
      </p>
    </main>
  );
}

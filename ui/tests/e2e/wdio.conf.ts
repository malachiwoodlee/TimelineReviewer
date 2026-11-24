// End-to-end config for the real app (SPEC section 4.5). macOS uses the embedded WebDriver
// (tauri-plugin-wdio-webdriver, compiled in by `--features e2e`), which listens on port 4445 inside
// the app. There is no wdio service: `onPrepare` launches the debug binary and waits for the port,
// and `onComplete` stops it. The specs use plain WebDriver `browser.execute`; nothing here needs
// `browser.tauri.*`, @wdio/tauri-service, or tauri-plugin-wdio (M10 item 4).
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const PORT = Number(process.env.TAURI_WEBDRIVER_PORT ?? 4445);

// The target directory comes from cargo itself (CARGO_TARGET_DIR or .cargo/config.toml), never $HOME.
function cargoTargetDir(): string {
  const meta = execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps", "--offline"], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return (JSON.parse(meta) as { target_directory: string }).target_directory;
}

const listening = (): Promise<boolean> =>
  new Promise((resolve) => {
    const s = net.connect({ port: PORT, host: "127.0.0.1" });
    s.once("connect", () => { s.destroy(); resolve(true); });
    s.once("error", () => resolve(false));
  });

let app: ChildProcess | null = null;

/** `document.visibilityState` of the app's window, read through a throwaway WebDriver session.
 * null when the driver does not answer. A hidden window (a VM or another app in front) stops
 * requestAnimationFrame, so the frame-driven specs could neither pass nor fail. */
async function visibility(): Promise<string | null> {
  const base = `http://127.0.0.1:${PORT}`;
  const post = async (url: string, body: unknown): Promise<{ value: any }> => {
    const r = await fetch(base + url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
    return (await r.json()) as { value: any };
  };
  try {
    const created = await post("/session", { capabilities: { alwaysMatch: { browserName: "tauri" } } });
    const id: string | undefined = created.value?.sessionId ?? (created as { sessionId?: string }).sessionId;
    if (!id) return null;
    const r = await post(`/session/${id}/execute/sync`, { script: "return document.visibilityState;", args: [] });
    await fetch(`${base}/session/${id}`, { method: "DELETE" }).catch(() => undefined);
    return typeof r.value === "string" ? r.value : null;
  } catch {
    return null;
  }
}

export const config = {
  runner: "local",
  hostname: "127.0.0.1",
  port: PORT,
  path: "/",
  specs: ["./**/*.e2e.ts"],
  maxInstances: 1,
  framework: "mocha",
  reporters: ["spec"],
  mochaOpts: { ui: "bdd", timeout: 120_000 },
  capabilities: [{ browserName: "tauri" }],
  logLevel: "info",
  async onPrepare() {
    await startApp();
  },
  // Each spec file gets a fresh app. Specs leave state behind that changes the next file's
  // behavior: a window that takes the focus (the Find window, or the Settings window's second
  // show; the native menu ignores grid and tab commands while another window is in front), a session opened by one file makes the
  // next file's Session > Save write in place, and the Find window stays alive.
  async onWorkerStart() {
    if (appStarts > 0) {
      await stopApp();
      await startApp();
    }
  },
  async onComplete() {
    await stopApp();
  },
};

let appStarts = 0;

/** Empties the private data and cache folders scripts/e2e.sh gives the app (TLE_APP_DATA_DIR,
 * TLE_CACHE_DIR). Layouts keep a file type's filter (SPEC L-03, as TLE does), so filter.e2e.ts's
 * text filter on the 10,000-row MFT fixture came back when open.e2e.ts opened the same file in
 * the next app (tle-kbu.103: "Visible lines 3,666"). Each spec file now starts from a first
 * launch. The folders themselves stay: the specs read their paths from the environment. */
function resetPrivateState(): void {
  for (const v of ["TLE_APP_DATA_DIR", "TLE_CACHE_DIR"]) {
    const dir = process.env[v];
    if (!dir || !fs.existsSync(dir)) continue;
    for (const name of fs.readdirSync(dir)) fs.rmSync(path.join(dir, name), { recursive: true, force: true });
  }
}

/** Launches the debug app and waits for its embedded WebDriver. */
async function startApp(): Promise<void> {
  // The previous instance must be gone before its port can be bound again.
  const gone = Date.now();
  while (await listening()) {
    if (Date.now() - gone > 15_000) throw new Error(`port ${PORT} stayed bound after the app was stopped`);
    await new Promise((r) => setTimeout(r, 250));
  }
  resetPrivateState(); // the old instance is gone (its port is free), so nothing is writing these folders
  const child = spawn(path.join(cargoTargetDir(), "debug/timeline-reviewer"), [], { stdio: "inherit" });
  app = child;
  appStarts += 1;
  // scripts/e2e.sh kills the app by this pid (after checking its executable path) when wdio dies
  // or times out, since pnpm puts wdio in a process group the script cannot signal.
  const pidDir = process.env.TLE_E2E_TMP;
  if (pidDir && child.pid !== undefined) fs.writeFileSync(path.join(pidDir, "app.pid"), String(child.pid));
  const t0 = Date.now();
  while (!(await listening())) {
    if (child.exitCode !== null) throw new Error(`the app exited with ${child.exitCode} before the WebDriver came up`);
    if (Date.now() - t0 > 60_000) throw new Error(`the embedded WebDriver did not listen on ${PORT} in 60 s`);
    await new Promise((r) => setTimeout(r, 250));
  }
  if ((await visibility()) === "hidden") {
    child.kill("SIGKILL");
    console.error("e2e: PENDING (app window hidden; bring it to front or close the VM window)");
    process.exit(3); // scripts/e2e.sh passes 3 through: not a pass, not a failure
  }
}

/** Stops the app: SIGTERM first (it may raise the exit prompt), SIGKILL when it is still up after 5 s. */
async function stopApp(): Promise<void> {
  const child = app;
  app = null;
  if (!child || child.exitCode !== null) return;
  const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
  child.kill("SIGTERM");
  const timer = setTimeout(() => child.kill("SIGKILL"), 5_000);
  await exited;
  clearTimeout(timer);
  if (process.env.TLE_E2E_TMP) fs.rmSync(path.join(process.env.TLE_E2E_TMP, "app.pid"), { force: true });
}

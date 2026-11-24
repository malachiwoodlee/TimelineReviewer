// M19 app shell against the real backend: Help ▸ Quick help opens its own window, About and
// Acknowledgements show the bundled licenses read from Rust, View ▸ Plugins lists every file type,
// and the skin switch repaints chrome and grid without a reload.
//
// Windows go through src-tauri/src/aux_windows.rs and help_windows.rs, which in this build create
// hidden windows and record each ("window" kind). Needs TLE_E2E_TMP (see scripts/e2e.sh).
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";

interface Dialog { kind: string; title: string; text: string }

const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const text = (testId: string) => ex<string | null>(`const e = document.querySelector('[data-testid="${testId}"]'); return e ? e.textContent : null;`);
const present = (testId: string) => ex<boolean>(`return !!document.querySelector('[data-testid="${testId}"]');`);
const click = (testId: string) => ex<boolean>(`const e = document.querySelector('[data-testid="${testId}"]'); if (!e) return false; e.click(); return true;`);

describe("M19 app shell", () => {
  before(async () => {
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await call("window.__tle.dialogs()");
  });

  it("Help ▸ Quick help opens a new window titled Quick Help per click, and nothing in the main page", async () => {
    await call("window.__tle.menu('help.quick_help')");
    await call("window.__tle.menu('help.quick_help')");
    await wait(async () => (await call<Dialog[]>("window.__tle.dialogs()")).filter((d) => d.kind === "window" && d.title === "Quick Help").length === 2, "not two Quick Help windows");
    expect(await present("quick-help")).toBe(false);
  });

  it("a window opened after a skin change gets the skin", async () => {
    await call("window.__tle.menu('tools.skin_dark')");
    await call("window.__tle.dialogs()");
    await call("window.__tle.menu('help.quick_help')");
    await wait(async () => (await call<Dialog[]>("window.__tle.dialogs()")).some((d) => d.title === "Quick Help" && d.text === "theme=Some(Dark)"), "Quick Help not created Dark");
    await call("window.__tle.menu('tools.skin_light')");
    await call("window.__tle.menu('help.quick_help')");
    await wait(async () => (await call<Dialog[]>("window.__tle.dialogs()")).some((d) => d.title === "Quick Help" && d.text === "theme=Some(Light)"), "Quick Help not created Light");
  });

  describe("Quit asks first (A-09)", () => {
    const sess = path.join(TMP, "m19-quit.tle_sess");
    const csvAt = (n: string) => {
      const p = path.join(TMP, n);
      fs.writeFileSync(p, "K,V\r\na,1\r\nb,2\r\n");
      return p;
    };
    const prompts = async () => (await call<Dialog[]>("window.__tle.dialogs()")).filter((d) => d.kind === "confirm");
    let a = "";
    let b = "";

    before(async () => {
      a = csvAt("m19-quit-a.csv");
      b = csvAt("m19-quit-b.csv");
      fs.rmSync(sess, { force: true });
      await call("window.__tle.setDialogs({confirm: true, saveFile: " + JSON.stringify(sess) + "})");
      await call(`window.__tle.open(${JSON.stringify([a])}, [])`);
      await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 1, "a did not open");
      await call("window.__tle.controller.saveSession()"); // the session file is now open and unchanged
      await call("window.__tle.dialogs()");
    });

    it("an unchanged session gets only 'Are you sure you want to exit?'", async () => {
      expect(await call<boolean>("window.__tle.controller.confirmExit()")).toBe(true);
      expect(await prompts()).toEqual([{ kind: "confirm", title: "Please confirm", text: "Are you sure you want to exit?" }]);
    });

    it("No keeps the app open and asks nothing more", async () => {
      await call("window.__tle.setDialogs({confirm: false})");
      expect(await call<boolean>("window.__tle.controller.confirmExit()")).toBe(false);
      expect((await prompts()).map((d) => d.text)).toEqual(["Are you sure you want to exit?"]);
      await call("window.__tle.setDialogs({confirm: true})");
    });

    it("a changed session asks to save; No leaves the file alone, Yes writes both files", async () => {
      await call(`window.__tle.open(${JSON.stringify([b])}, [])`);
      await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 2, "b did not open");
      await call("window.__tle.dialogs()");
      const before = fs.readFileSync(sess, "utf8");
      await call("window.__tle.setDialogs({confirm: true, exitSave: false})");
      expect(await call<boolean>("window.__tle.controller.confirmExit()")).toBe(true);
      expect(await prompts()).toEqual([
        { kind: "confirm", title: "Please confirm", text: "Are you sure you want to exit?" },
        { kind: "confirm", title: "Please confirm", text: "Save session before exiting?" },
      ]);
      expect(fs.readFileSync(sess, "utf8")).toBe(before);
      await call("window.__tle.setDialogs({confirm: true, exitSave: true})");
      expect(await call<boolean>("window.__tle.controller.confirmExit()")).toBe(true);
      expect((await prompts()).map((d) => d.text)).toEqual(["Are you sure you want to exit?", "Save session before exiting?"]);
      const after = fs.readFileSync(sess, "utf8");
      expect(after).toContain("m19-quit-a.csv");
      expect(after).toContain("m19-quit-b.csv");
      // Saved: the session is unchanged again, so the next Quit asks only the first question.
      await call("window.__tle.controller.confirmExit()");
      expect((await prompts()).map((d) => d.text)).toEqual(["Are you sure you want to exit?"]);
    });

    after(async () => {
      await call("window.__tle.setDialogs({confirm: true})");
      await call("window.__tle.controller.closeAll()");
      await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 0, "tabs did not close");
    });
  });

  it("View ▸ Plugins lists every file type with the first one's fields filled", async () => {
    await call("window.__tle.menu('view.plugins')");
    await wait(() => present("plugins"), "Plugins did not open");
    await wait(async () => /^Plugins loaded: [1-9]\d*$/.test((await text("plugins-header")) ?? ""), "no plugin count");
    expect(await ex<string>("return document.querySelector('[data-testid=\"plugin-guid\"]').value;")).toMatch(/^[0-9a-f-]{36}$/);
    expect(await ex<string>("return document.querySelector('[data-testid=\"plugin-name\"]').value;")).not.toBe("");
    expect(await click("plugins-ok")).toBe(true);
    await wait(async () => !(await present("plugins")), "Plugins did not close");
  });

  for (const id of ["help.about", "app.about"]) {
    it(`${id} shows About, and Acknowledgements lists and reads the bundled licenses`, async () => {
      await call(`window.__tle.menu('${id}')`);
      await wait(() => present("about"), "About did not open");
      expect(await text("about-product")).toMatch(/^TimelineReviewer v\d+\.\d+\.\d+.*: a macOS implementation of Eric Zimmerman's Timeline Explorer\.$/);
      expect(await text("about-copyright")).toBe("© 2026 Malachi Woodlee. MIT License.");
      expect(await text("about-affiliation")).toBe("Not affiliated with or endorsed by Eric Zimmerman.");
      await click("about-acknowledgements");
      await wait(() => present("notice-LICENSE"), "no notice list");
      for (const n of ["THIRD-PARTY-NOTICES.md", "third-party/LICENSE-TimelineExplorer.txt", "third-party/LICENSE-TLEFilePlugins.txt"]) {
        expect(await present(`notice-${n}`)).toBe(true);
      }
      await wait(async () => ((await text("notice-text")) ?? "").includes("MIT License"), "LICENSE text not shown");
      await click("notice-third-party/LICENSE-TLEFilePlugins.txt");
      await wait(async () => ((await text("notice-text")) ?? "").includes("Zimmerman"), "plugin license not shown");
      await click("acknowledgements-ok");
      await wait(async () => !(await present("acknowledgements")) && !(await present("about")), "dialog did not close");
    });
  }

  it("the tools link asks Rust to open the page (recorded, not launched)", async () => {
    await call("window.__tle.menu('help.about')");
    await wait(() => present("about"), "About did not open");
    await click("about-tools-link");
    await wait(async () => (await call<Dialog[]>("window.__tle.dialogs()")).some((d) => d.kind === "link" && d.text === "https://ericzimmerman.github.io/"), "link not requested");
    await click("about-ok");
  });

  it("the skin switch repaints chrome and grid with no reload", async () => {
    const file = path.join(TMP, "m19-skin.csv");
    fs.writeFileSync(file, ["K,V", ...Array.from({ length: 30 }, (_, i) => `row${i},value${i}`)].join("\r\n") + "\r\n");
    await call(`window.__tle.open(${JSON.stringify([file])}, [])`);
    await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) > 0, "file did not open");
    await ex("window.__m19 = 'same page'; return true;");
    // Mean luminance of the biggest canvas: the grid body.
    const lum = () => ex<number>(`
      const cs = [...document.querySelectorAll('canvas')].sort((a, b) => b.width * b.height - a.width * a.height);
      const c = cs[0]; if (!c) return -1;
      const d = c.getContext('2d').getImageData(0, 0, Math.min(c.width, 400), Math.min(c.height, 300)).data;
      let s = 0; for (let i = 0; i < d.length; i += 4) s += (d[i] + d[i + 1] + d[i + 2]) / 3;
      return s / (d.length / 4);`);
    await call("window.__tle.menu('tools.skin_light')");
    await wait(async () => (await ex<string>("return getComputedStyle(document.body).backgroundColor;")) === "rgb(255, 255, 255)", "light chrome");
    await browser.pause(400);
    const light = await lum();
    await call("window.__tle.menu('tools.skin_dark')");
    await wait(async () => (await ex<string>("return getComputedStyle(document.body).backgroundColor;")) !== "rgb(255, 255, 255)", "dark chrome");
    await browser.pause(400);
    const dark = await lum();
    expect(light).toBeGreaterThan(0);
    expect(dark).toBeGreaterThanOrEqual(0);
    expect(dark).toBeLessThan(light);
    expect(await ex<string>("return window.__m19;")).toBe("same page"); // no reload
    await call("window.__tle.menu('tools.skin_light')");
    await call("window.__tle.setDialogs({confirm: true})");
    await call("window.__tle.controller.closeAll()");
    await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 0, "tabs did not close");
  });
});

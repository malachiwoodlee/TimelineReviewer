import { browser, expect } from "@wdio/globals";

describe("TimelineReviewer smoke", () => {
  before(async () => {
    // Earlier specs leave tabs open (or the mock backend loaded): start from a fresh real-backend page.
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await browser.waitUntil(async () => (await browser.execute("return !!(window.__tle && window.__tle.controller);")) === true, { timeout: 30_000 });
  });

  it("launches and reports the window title", async () => {
    await expect(browser).toHaveTitle("TimelineReviewer");
    const empty = await browser.$('[data-testid="empty-state"]');
    await expect(empty).toBeDisplayed();
  });

  it("answers an invoke round-trip through the Rust side", async () => {
    // `plugin:app|version` is a core command (core:default); the reply comes from Rust, so this
    // proves IPC works in the real window, not only that the HTML loaded. The e2e build sets
    // `app.withGlobalTauri`, which exposes `window.__TAURI__`. The script goes through plain
    // WebDriver execute (the embedded driver awaits the returned promise) because the
    // `browser.tauri.*` helpers need the separate tauri-plugin-wdio plugin, which M10 doesn't add.
    const version = await browser.execute("return window.__TAURI__.core.invoke('plugin:app|version');");
    expect(version).toBe("0.1.0");
  });
});

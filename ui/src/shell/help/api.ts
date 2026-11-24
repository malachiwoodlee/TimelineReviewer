// What About and Plugins ask of Rust. Tests swap `helpServices`.

import { invoke } from "@tauri-apps/api/core";

export interface PluginRow { name: string; author: string; guid: string; description: string }

export interface HelpServices {
  version(): Promise<string>;
  plugins(): Promise<PluginRow[]>;
  noticeNames(): Promise<string[]>;
  noticeText(name: string): Promise<string>;
  openToolsPage(): Promise<void>;
}

export const helpServices: HelpServices = {
  async version() {
    try {
      const { getVersion } = await import("@tauri-apps/api/app");
      return await getVersion();
    } catch {
      return "";
    }
  },
  plugins: () => invoke<PluginRow[]>("plugins_info"),
  noticeNames: () => invoke<string[]>("notice_list"),
  noticeText: (name) => invoke<string>("notice_read", { name }),
  openToolsPage: () => invoke<void>("open_tools_page"),
};

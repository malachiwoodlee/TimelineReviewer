import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { TauriBackend } from "./backend/tauri";
import { App } from "./shell/App";
import { FindWindow, isFindWindow } from "./shell/find";
import { CellViewer } from "./details/CellViewer";
import { DetailsWindow } from "./details/DetailsWindow";
import { QuickHelpWindow } from "./shell/help/QuickHelpWindow";
import { SettingsWindow, tauriSettingsHost } from "./shell/SettingsWindow";
import { auxWindowKind, tauriAuxHost } from "./details/auxHost";

const aux = auxWindowKind();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {/* The Find across files window is a second webview on this bundle (S-07); so are Cell contents and Details (D-04, D-05). */}
    {isFindWindow() ? (
      <FindWindow api={new TauriBackend()} />
    ) : aux === "cell" ? (
      <CellViewer host={tauriAuxHost} />
    ) : aux === "details" ? (
      <DetailsWindow host={tauriAuxHost} />
    ) : aux === "quickhelp" ? (
      <QuickHelpWindow host={tauriAuxHost} />
    ) : aux === "settings" ? (
      <SettingsWindow host={tauriSettingsHost} aux={tauriAuxHost} />
    ) : (
      <App />
    )}
  </StrictMode>,
);

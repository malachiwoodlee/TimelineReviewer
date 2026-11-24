// Help ▸ About (and the App menu's About): product, version, copyright, and the Acknowledgements
// view, which lists every bundled license and notice and shows the one chosen.

import { useEffect, useState } from "react";
import { Modal } from "../format/HighlightRuleDialog";
import { helpServices, type HelpServices } from "./api";

export const ABOUT_TITLE = "About TimelineReviewer";
export const ABOUT_COPYRIGHT = "© 2026 Malachi Woodlee. MIT License.";
export const ABOUT_AFFILIATION = "Not affiliated with or endorsed by Eric Zimmerman.";
export const ABOUT_DESCRIPTION = "a macOS implementation of Eric Zimmerman's Timeline Explorer.";

/** The product line: "TimelineReviewer v<version>: a macOS implementation of ...". */
export const productLine = (version: string): string =>
  `TimelineReviewer${version ? ` v${version}` : ""}: ${ABOUT_DESCRIPTION}`;

export function AboutDialog({ onClose, services = helpServices }: { onClose: () => void; services?: HelpServices }) {
  const [version, setVersion] = useState("");
  const [acks, setAcks] = useState(false);
  useEffect(() => {
    let gone = false;
    void services.version().then((v) => { if (!gone) setVersion(v); }, () => {});
    return () => { gone = true; };
  }, [services]);
  if (acks) return <Acknowledgements services={services} onBack={() => setAcks(false)} onClose={onClose} />;
  return (
    <Modal title={ABOUT_TITLE} testId="about" onCancel={onClose} onSubmit={onClose} width={420}>
      <p data-testid="about-product" style={{ margin: 0 }}>{productLine(version)}</p>
      <p data-testid="about-copyright" style={{ margin: 0 }}>{ABOUT_COPYRIGHT}</p>
      <p data-testid="about-affiliation" style={{ margin: 0 }}>{ABOUT_AFFILIATION}</p>
      <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
        <button type="button" data-testid="about-tools-link" onClick={() => void services.openToolsPage().catch(() => {})}>
          Eric Zimmerman's tools
        </button>
        <button type="button" data-testid="about-acknowledgements" onClick={() => setAcks(true)}>Acknowledgements</button>
        <button type="submit" data-testid="about-ok" style={{ marginLeft: "auto" }}>OK</button>
      </div>
    </Modal>
  );
}

function Acknowledgements({ services, onBack, onClose }: { services: HelpServices; onBack: () => void; onClose: () => void }) {
  const [names, setNames] = useState<string[] | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [text, setText] = useState("");
  useEffect(() => {
    let gone = false;
    void services.noticeNames().then(
      (n) => { if (!gone) { setNames(n); setPicked(n[0] ?? null); } },
      () => { if (!gone) setNames([]); },
    );
    return () => { gone = true; };
  }, [services]);
  useEffect(() => {
    if (picked === null) { setText(""); return; }
    let gone = false;
    void services.noticeText(picked).then(
      (t) => { if (!gone) setText(t); },
      (e: unknown) => { if (!gone) setText(String(e)); },
    );
    return () => { gone = true; };
  }, [services, picked]);
  return (
    <Modal title="Acknowledgements" testId="acknowledgements" onCancel={onClose} onSubmit={onClose} width={760}>
      <div style={{ display: "flex", gap: 8, height: 380 }}>
        <ul data-testid="notice-list" style={{ listStyle: "none", margin: 0, padding: 0, width: 250, overflowY: "auto", border: "1px solid var(--border)" }}>
          {(names ?? []).map((n) => (
            <li key={n}>
              <button
                type="button" data-testid={`notice-${n}`} aria-pressed={picked === n} onClick={() => setPicked(n)}
                style={{ display: "block", width: "100%", textAlign: "left", border: 0, padding: "3px 6px", font: "inherit", background: picked === n ? "var(--accent)" : "transparent", color: picked === n ? "#fff" : "inherit" }}
              >
                {n}
              </button>
            </li>
          ))}
        </ul>
        <pre data-testid="notice-text" style={{ flex: 1, margin: 0, padding: 6, overflow: "auto", whiteSpace: "pre-wrap", border: "1px solid var(--border)", userSelect: "text" }}>{text}</pre>
      </div>
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <button type="button" data-testid="acknowledgements-back" onClick={onBack}>Back</button>
        <button type="submit" data-testid="acknowledgements-ok">OK</button>
      </div>
    </Modal>
  );
}

import {
  Layers,
  Redo2,
  RefreshCw,
  Scissors,
  Undo2,
} from "lucide-react";
import type { ConnectionStatus, DocSummary } from "../protocol/types";
import type { ViewPreset } from "../viewport/pickId";

const TOOLBAR_VIEW_PRESETS: ReadonlyArray<ViewPreset> = [
  "Iso",
  "Front",
  "Top",
  "Right",
  "Fit",
];

export interface DocumentTabsProps {
  connectionStatus: ConnectionStatus;
  docs: DocSummary[];
  activeDocId: string | null;
  sectionEnabled: boolean;
  onSelectDoc: (docId: string) => void;
  onRefreshDocs: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onViewPreset: (preset: ViewPreset) => void;
  onToggleSection: () => void;
}

const STATUS_LABELS: Record<ConnectionStatus, string> = {
  connected: "Connected",
  connecting: "Connecting",
  disconnected: "Disconnected",
};

/**
 * Form C top toolbar providing daemon connection indicator, multi-document tabs,
 * undo/redo history controls, `+Z`-up camera presets, and section plane toggle.
 */
export function DocumentTabs({
  connectionStatus,
  docs,
  activeDocId,
  sectionEnabled,
  onSelectDoc,
  onRefreshDocs,
  onUndo,
  onRedo,
  onViewPreset,
  onToggleSection,
}: DocumentTabsProps) {
  const hasActiveDoc = activeDocId !== null;

  return (
    <header className="topbar" aria-label="Document and viewport toolbar">
      <div className="topbar-left">
        <div className="brand-badge" title="cad-engine live viewport">
          <Layers size={15} className="brand-icon" />
          <span className="brand-title">CAD</span>
        </div>

        <span
          className={`conn-badge conn-badge--${connectionStatus}`}
          title={`WebSocket status: ${STATUS_LABELS[connectionStatus]}`}
        >
          <span className="conn-dot" />
          {STATUS_LABELS[connectionStatus]}
        </span>

        <button
          type="button"
          className="tool-btn tool-btn--icon"
          onClick={onRefreshDocs}
          title="Refresh document list (list_docs)"
          aria-label="Refresh document list"
        >
          <RefreshCw size={14} />
        </button>
      </div>

      <div className="doc-tabs-strip" role="tablist" aria-label="Open CAD documents">
        {docs.length === 0 ? (
          <div className="doc-tabs-empty">
            No open documents — waiting for daemon session
          </div>
        ) : (
          docs.map((doc) => {
            const isActive = doc.doc_id === activeDocId;
            return (
              <button
                key={doc.doc_id}
                type="button"
                role="tab"
                aria-selected={isActive}
                className={`doc-tab ${isActive ? "doc-tab--active" : ""}`}
                onClick={() => onSelectDoc(doc.doc_id)}
                title={`${doc.name} (${doc.doc_id}) — ${doc.feature_count} features`}
              >
                <span className="doc-tab-name">{doc.name}</span>
                <span className="doc-tab-version">v{doc.version}</span>
              </button>
            );
          })
        )}
      </div>

      <div className="topbar-right">
        <div className="tool-group" role="group" aria-label="History actions">
          <button
            type="button"
            className="tool-btn tool-btn--icon"
            disabled={!hasActiveDoc}
            onClick={onUndo}
            title="Undo (Ctrl+Z)"
            aria-label="Undo"
          >
            <Undo2 size={14} />
          </button>
          <button
            type="button"
            className="tool-btn tool-btn--icon"
            disabled={!hasActiveDoc}
            onClick={onRedo}
            title="Redo (Ctrl+Y)"
            aria-label="Redo"
          >
            <Redo2 size={14} />
          </button>
        </div>

        <div className="tool-divider" />

        <div className="tool-group" role="group" aria-label="Camera presets">
          {TOOLBAR_VIEW_PRESETS.map((preset) => (
            <button
              key={preset}
              type="button"
              className="tool-btn tool-btn--preset"
              onClick={() => onViewPreset(preset)}
              title={`Switch camera to ${preset} view`}
            >
              {preset}
            </button>
          ))}
        </div>

        <div className="tool-divider" />

        <button
          type="button"
          className={`tool-btn tool-btn--section ${sectionEnabled ? "tool-btn--active" : ""}`}
          aria-pressed={sectionEnabled}
          onClick={onToggleSection}
          title="Toggle interactive section plane"
        >
          <Scissors size={14} />
          <span>Section</span>
        </button>
      </div>
    </header>
  );
}

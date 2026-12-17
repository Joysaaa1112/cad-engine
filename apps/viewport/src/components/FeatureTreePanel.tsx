import { Fragment } from "react";
import { AlertTriangle, Eye, EyeOff, Layers } from "lucide-react";
import type { DocStatePayload, FeatureEvalStatus } from "../protocol/types";
import { formatFeatureError } from "./uiHelpers";

export interface FeatureTreePanelProps {
  docState: DocStatePayload | null;
  onSuppressFeature: (featureId: string, suppressed: boolean) => void;
  onSetRollback: (cursor: string | null) => void;
}

function getStatusBadge(status: FeatureEvalStatus, suppressed: boolean): {
  label: string;
  variant: "ok" | "suppressed" | "rolledback" | "error";
  errorDetail: string | null;
} {
  const errorDetail = formatFeatureError(status);
  if (errorDetail !== null) {
    return { label: "ERR", variant: "error", errorDetail };
  }
  if (status === "RolledBack") {
    return { label: "ROLL", variant: "rolledback", errorDetail: null };
  }
  if (status === "Suppressed" || suppressed) {
    return { label: "SUPP", variant: "suppressed", errorDetail: null };
  }
  return { label: "OK", variant: "ok", errorDetail: null };
}

interface RollbackBarProps {
  isRolledBack: boolean;
  onRollToEnd: () => void;
}

function RollbackCursorBar({ isRolledBack, onRollToEnd }: RollbackBarProps) {
  return (
    <div
      className={`rollback-bar ${isRolledBack ? "rollback-bar--active" : ""}`}
      role="separator"
      aria-label="Feature tree rollback cursor"
    >
      <div className="rollback-bar-line" />
      <div className="rollback-bar-pill">
        <span className="rollback-bar-label">
          {isRolledBack ? "Rollback Cursor" : "End of Tree"}
        </span>
        {isRolledBack && (
          <button
            type="button"
            className="rollback-end-btn"
            onClick={onRollToEnd}
            title="Clear rollback cursor and rebuild all features"
          >
            Roll to end
          </button>
        )}
      </div>
      <div className="rollback-bar-line" />
    </div>
  );
}

/**
 * Left CAD sidebar displaying the ordered parametric feature history, per-feature
 * suppression toggles, status badges, and an interactive rollback cursor bar.
 */
export function FeatureTreePanel({
  docState,
  onSuppressFeature,
  onSetRollback,
}: FeatureTreePanelProps) {
  const features = docState?.features ?? [];
  const rollbackCursor = docState?.rollback_cursor ?? null;
  const cursorIdx =
    rollbackCursor === null
      ? -1
      : features.findIndex((feat) => feat.id === rollbackCursor);

  return (
    <aside className="sidebar sidebar--left" aria-label="Feature tree">
      <div className="panel-header">
        <div className="panel-header-title">
          <Layers size={14} />
          <span>Feature Tree</span>
        </div>
        {docState !== null && (
          <span className="panel-header-meta">
            {features.length} {features.length === 1 ? "node" : "nodes"}
          </span>
        )}
      </div>

      <div className="panel-scroll">
        {docState === null ? (
          <div className="panel-empty">
            Select or open a document to inspect its feature tree.
          </div>
        ) : features.length === 0 ? (
          <div className="panel-empty">
            No features yet in <span className="mono">{docState.doc_name}</span>.
          </div>
        ) : (
          <div className="feature-list">
            {features.map((feature, idx) => {
              const isCursorHere = rollbackCursor === feature.id;
              const isRolledBack =
                feature.status === "RolledBack" ||
                (cursorIdx >= 0 && idx > cursorIdx);
              const badge = getStatusBadge(feature.status, feature.suppressed);

              return (
                <Fragment key={feature.id}>
                  <div
                    className={`feature-row ${isRolledBack ? "feature-row--rolled" : ""} ${isCursorHere ? "feature-row--cursor" : ""}`}
                  >
                    <div className="feature-row-main">
                      <span className="feature-idx">{idx + 1}</span>
                      <span className="feature-kind">{feature.kind_name}</span>
                      <span className="feature-name" title={`${feature.name} (${feature.id})`}>
                        {feature.name}
                      </span>
                      <span
                        className={`status-pill status-pill--${badge.variant}`}
                        title={badge.errorDetail ?? badge.label}
                      >
                        {badge.variant === "error" && (
                          <AlertTriangle size={11} className="status-pill-icon" />
                        )}
                        {badge.label}
                      </span>
                    </div>

                    {badge.errorDetail !== null && (
                      <div className="feature-error-detail" title={badge.errorDetail}>
                        {badge.errorDetail}
                      </div>
                    )}

                    <div className="feature-row-actions">
                      <button
                        type="button"
                        className={`mini-btn ${feature.suppressed ? "mini-btn--muted" : ""}`}
                        onClick={() =>
                          onSuppressFeature(feature.id, !feature.suppressed)
                        }
                        title={
                          feature.suppressed
                            ? `Unsuppress ${feature.name}`
                            : `Suppress ${feature.name}`
                        }
                        aria-label={
                          feature.suppressed
                            ? `Unsuppress ${feature.name}`
                            : `Suppress ${feature.name}`
                        }
                      >
                        {feature.suppressed ? (
                          <EyeOff size={13} />
                        ) : (
                          <Eye size={13} />
                        )}
                        <span>{feature.suppressed ? "Unsuppress" : "Suppress"}</span>
                      </button>

                      <button
                        type="button"
                        className={`mini-btn ${isCursorHere ? "mini-btn--accent" : ""}`}
                        onClick={() =>
                          onSetRollback(isCursorHere ? null : feature.id)
                        }
                        title={
                          isCursorHere
                            ? "Click to roll forward to end"
                            : `Roll back tree after ${feature.name}`
                        }
                      >
                        {isCursorHere ? "Roll to end" : "Roll here"}
                      </button>
                    </div>
                  </div>

                  {isCursorHere && (
                    <RollbackCursorBar
                      isRolledBack={true}
                      onRollToEnd={() => onSetRollback(null)}
                    />
                  )}
                </Fragment>
              );
            })}

            {cursorIdx < 0 && (
              <RollbackCursorBar
                isRolledBack={rollbackCursor !== null}
                onRollToEnd={() => onSetRollback(null)}
              />
            )}
          </div>
        )}
      </div>
    </aside>
  );
}

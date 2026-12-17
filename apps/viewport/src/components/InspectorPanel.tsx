import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Crosshair,
  Scissors,
  SlidersHorizontal,
  X,
} from "lucide-react";
import type {
  DocStatePayload,
  ParamDef,
  SectionAxis,
  SectionPlaneState,
  TopoInspectItem,
  WsErrorPayload,
} from "../protocol/types";
import type { ViewportBounds } from "../viewport/CadSceneController";
import {
  computeSliderRange,
  createKeyedDebouncer,
  formatNumericForExpr,
  formatParamUnit,
  formatTopoMeasure,
  formatVec3,
  getSectionAxisBounds,
  parseNumericExpression,
  sortParamEntries,
} from "./uiHelpers";

const PARAM_SLIDER_DEBOUNCE_MS = 50;
const SECTION_AXES: ReadonlyArray<SectionAxis> = ["x", "y", "z"];

export interface InspectorPanelProps {
  activeDocId: string | null;
  docState: DocStatePayload | null;
  selectionItems: TopoInspectItem[];
  sectionPlane: SectionPlaneState;
  viewportBounds: ViewportBounds | null;
  lastError: WsErrorPayload | null;
  onSetParam: (name: string, expression: string) => void;
  onSetSectionPlane: (patch: Partial<SectionPlaneState>) => void;
  onClearSelection: () => void;
  onClearError: () => void;
}

interface ParamRowProps {
  name: string;
  param: ParamDef;
  onCommit: (name: string, expression: string) => void;
  onScheduleSlide: (name: string, expression: string) => void;
  onFlushSlide: (name: string) => void;
  onCancelSlide: (name: string) => void;
}

function ParamRow({
  name,
  param,
  onCommit,
  onScheduleSlide,
  onFlushSlide,
  onCancelSlide,
}: ParamRowProps) {
  const [draftExpr, setDraftExpr] = useState(param.expression);
  const [isDragging, setIsDragging] = useState(false);
  const [isEditingText, setIsEditingText] = useState(false);
  const dragAnchorRef = useRef<number | null>(null);
  const prevServerExprRef = useRef(param.expression);
  const pendingSlideExprRef = useRef<string | null>(null);
  const reconcileTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestServerExprRef = useRef(param.expression);
  latestServerExprRef.current = param.expression;

  const clearReconcileTimer = () => {
    if (reconcileTimerRef.current !== null) {
      globalThis.clearTimeout(reconcileTimerRef.current);
      reconcileTimerRef.current = null;
    }
  };

  useEffect(() => clearReconcileTimer, []);

  useEffect(() => {
    if (param.expression === prevServerExprRef.current) {
      return;
    }
    prevServerExprRef.current = param.expression;

    if (pendingSlideExprRef.current !== null) {
      if (param.expression === pendingSlideExprRef.current) {
        pendingSlideExprRef.current = null;
        clearReconcileTimer();
      } else {
        return;
      }
    }

    if (!isDragging && !isEditingText) {
      setDraftExpr(param.expression);
    }
  }, [param.expression, isDragging, isEditingText]);

  const unitLabel = formatParamUnit(param.unit);
  const numericValue = parseNumericExpression(draftExpr);
  const anchorValue =
    isDragging && dragAnchorRef.current !== null
      ? dragAnchorRef.current
      : numericValue;

  const sliderRange = useMemo(
    () =>
      anchorValue !== null ? computeSliderRange(anchorValue, param.unit) : null,
    [anchorValue, param.unit],
  );

  const commitTextDraft = () => {
    const trimmed = draftExpr.trim();
    if (trimmed.length === 0) {
      setDraftExpr(param.expression);
      return;
    }
    if (trimmed !== param.expression) {
      pendingSlideExprRef.current = null;
      clearReconcileTimer();
      onCancelSlide(name);
      onCommit(name, trimmed);
    }
  };

  const finishDrag = () => {
    if (!isDragging && pendingSlideExprRef.current === null) {
      return;
    }
    setIsDragging(false);
    dragAnchorRef.current = null;
    onFlushSlide(name);
    if (pendingSlideExprRef.current === latestServerExprRef.current) {
      pendingSlideExprRef.current = null;
      clearReconcileTimer();
      return;
    }
    clearReconcileTimer();
    if (pendingSlideExprRef.current !== null) {
      reconcileTimerRef.current = globalThis.setTimeout(() => {
        reconcileTimerRef.current = null;
        pendingSlideExprRef.current = null;
        setDraftExpr(latestServerExprRef.current);
      }, 400);
    }
  };

  return (
    <div className="param-row">
      <div className="param-row-header">
        <label className="param-name" htmlFor={`param-input-${name}`}>
          {name}
        </label>
        <div className="param-input-wrap">
          <input
            id={`param-input-${name}`}
            type="text"
            className="param-expr-input mono"
            value={draftExpr}
            onFocus={() => {
              pendingSlideExprRef.current = null;
              clearReconcileTimer();
              setIsEditingText(true);
            }}
            onChange={(e) => setDraftExpr(e.target.value)}
            onBlur={() => {
              setIsEditingText(false);
              commitTextDraft();
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.currentTarget.blur();
              } else if (e.key === "Escape") {
                pendingSlideExprRef.current = null;
                clearReconcileTimer();
                setDraftExpr(param.expression);
                setIsEditingText(false);
                e.currentTarget.blur();
              }
            }}
          />
          {unitLabel !== "" && <span className="param-unit">{unitLabel}</span>}
        </div>
      </div>

      {sliderRange !== null && numericValue !== null && (
        <div className="param-slider-wrap">
          <input
            type="range"
            className="cad-slider"
            min={sliderRange.min}
            max={sliderRange.max}
            step={sliderRange.step}
            value={Math.min(
              sliderRange.max,
              Math.max(sliderRange.min, numericValue),
            )}
            aria-label={`${name} slider`}
            onPointerDown={() => {
              clearReconcileTimer();
              if (!isDragging) {
                dragAnchorRef.current = numericValue;
                setIsDragging(true);
              }
            }}
            onPointerUp={finishDrag}
            onPointerCancel={finishDrag}
            onBlur={finishDrag}
            onChange={(e) => {
              clearReconcileTimer();
              if (!isDragging && dragAnchorRef.current === null) {
                dragAnchorRef.current = numericValue;
              }
              const nextNum = Number(e.target.value);
              const nextExpr = formatNumericForExpr(nextNum, sliderRange.step);
              pendingSlideExprRef.current = nextExpr;
              setDraftExpr(nextExpr);
              onScheduleSlide(name, nextExpr);
            }}
          />
          <div className="param-slider-bounds mono">
            <span>{sliderRange.min}</span>
            <span>{sliderRange.max}</span>
          </div>
        </div>
      )}
    </div>
  );
}

/**
 * Right CAD inspector sidebar housing daemon error alerts, live parameter
 * expressions & debounced sliders, bounded section plane controls, and active
 * topological selection inspection.
 */
export function InspectorPanel({
  activeDocId,
  docState,
  selectionItems,
  sectionPlane,
  viewportBounds,
  lastError,
  onSetParam,
  onSetSectionPlane,
  onClearSelection,
  onClearError,
}: InspectorPanelProps) {
  const onSetParamRef = useRef(onSetParam);
  onSetParamRef.current = onSetParam;

  const debouncer = useMemo(
    () =>
      createKeyedDebouncer<string>(PARAM_SLIDER_DEBOUNCE_MS, (name, expr) => {
        onSetParamRef.current(name, expr);
      }),
    [],
  );

  useEffect(() => {
    debouncer.dispose();
  }, [activeDocId, debouncer]);

  useEffect(() => () => debouncer.dispose(), [debouncer]);

  const sortedParams = useMemo(
    () => (docState !== null ? sortParamEntries(docState.params.params) : []),
    [docState],
  );

  const sectionBounds = useMemo(
    () => getSectionAxisBounds(viewportBounds, sectionPlane.axis),
    [viewportBounds, sectionPlane.axis],
  );

  const clampedSectionOffset = Math.min(
    sectionBounds.max,
    Math.max(sectionBounds.min, sectionPlane.offset),
  );

  return (
    <aside className="sidebar sidebar--right" aria-label="Inspector">
      {lastError !== null && (
        <div className="error-banner" role="alert">
          <div className="error-banner-body">
            <AlertTriangle size={14} className="error-banner-icon" />
            <div className="error-banner-text">
              <span className="error-banner-code mono">{lastError.code}</span>
              <span>{lastError.message}</span>
            </div>
          </div>
          <button
            type="button"
            className="error-dismiss-btn"
            onClick={onClearError}
            aria-label="Dismiss error"
            title="Dismiss error"
          >
            <X size={13} />
          </button>
        </div>
      )}

      <div className="panel-scroll">
        <section className="inspector-section" aria-label="Global Parameters">
          <div className="panel-header panel-header--sub">
            <div className="panel-header-title">
              <SlidersHorizontal size={14} />
              <span>Global Parameters</span>
            </div>
            <span className="panel-header-meta">{sortedParams.length}</span>
          </div>

          <div className="section-body">
            {docState === null ? (
              <div className="panel-empty-inline">No active document.</div>
            ) : sortedParams.length === 0 ? (
              <div className="panel-empty-inline">No parameters defined.</div>
            ) : (
              sortedParams.map(([name, param]) => (
                <ParamRow
                  key={`${docState.doc_id}:${name}`}
                  name={name}
                  param={param}
                  onCommit={(paramName, expr) => {
                    debouncer.cancel(paramName);
                    onSetParam(paramName, expr);
                  }}
                  onScheduleSlide={(paramName, expr) =>
                    debouncer.schedule(paramName, expr)
                  }
                  onFlushSlide={(paramName) => debouncer.flush(paramName)}
                  onCancelSlide={(paramName) => debouncer.cancel(paramName)}
                />
              ))
            )}
          </div>
        </section>

        <section className="inspector-section" aria-label="Section Plane">
          <div className="panel-header panel-header--sub">
            <div className="panel-header-title">
              <Scissors size={14} />
              <span>Section Plane</span>
            </div>
            <label className="toggle-label">
              <input
                type="checkbox"
                checked={sectionPlane.enabled}
                onChange={(e) =>
                  onSetSectionPlane({ enabled: e.target.checked })
                }
              />
              <span>Enable</span>
            </label>
          </div>

          <div className="section-body">
            <div className="section-controls-row">
              <div className="axis-pills" role="group" aria-label="Section axis">
                {SECTION_AXES.map((axis) => (
                  <button
                    key={axis}
                    type="button"
                    className={`axis-pill ${sectionPlane.axis === axis ? "axis-pill--active" : ""}`}
                    onClick={() => {
                      const nextBounds = getSectionAxisBounds(
                        viewportBounds,
                        axis,
                      );
                      const inRange =
                        clampedSectionOffset >= nextBounds.min &&
                        clampedSectionOffset <= nextBounds.max;
                      onSetSectionPlane({
                        axis,
                        ...(inRange
                          ? { offset: clampedSectionOffset }
                          : {
                              offset: Number(
                                (
                                  (nextBounds.min + nextBounds.max) *
                                  0.5
                                ).toFixed(2),
                              ),
                            }),
                      });
                    }}
                  >
                    {axis.toUpperCase()}
                  </button>
                ))}
              </div>

              <button
                type="button"
                className={`mini-btn ${sectionPlane.flipped ? "mini-btn--accent" : ""}`}
                aria-pressed={sectionPlane.flipped}
                onClick={() =>
                  onSetSectionPlane({ flipped: !sectionPlane.flipped })
                }
              >
                Flip Normal
              </button>
            </div>

            <div className="param-slider-wrap">
              <div className="section-offset-header">
                <span className="section-offset-label">
                  Offset ({sectionPlane.axis.toUpperCase()})
                </span>
                <span className="section-offset-value mono">
                  {clampedSectionOffset.toFixed(2)} mm
                </span>
              </div>
              <input
                type="range"
                className="cad-slider"
                min={sectionBounds.min}
                max={sectionBounds.max}
                step={sectionBounds.step}
                value={clampedSectionOffset}
                aria-label="Section plane offset"
                onChange={(e) =>
                  onSetSectionPlane({ offset: Number(e.target.value) })
                }
              />
              <div className="param-slider-bounds mono">
                <span>{sectionBounds.min.toFixed(1)}</span>
                <span>{sectionBounds.max.toFixed(1)}</span>
              </div>
            </div>
          </div>
        </section>

        <section className="inspector-section" aria-label="Active Selection">
          <div className="panel-header panel-header--sub">
            <div className="panel-header-title">
              <Crosshair size={14} />
              <span>Active Selection</span>
            </div>
            <button
              type="button"
              className="mini-btn"
              disabled={activeDocId === null || selectionItems.length === 0}
              onClick={onClearSelection}
            >
              Clear
            </button>
          </div>

          <div className="selection-subtitle">
            Synced to daemon — readable by AI via{" "}
            <code className="mono">viewport_get_selection</code>
          </div>

          <div className="section-body">
            {selectionItems.length === 0 ? (
              <div className="panel-empty-inline">
                Click a face or edge in the viewport to select it.
              </div>
            ) : (
              <div className="selection-list">
                {selectionItems.map((item) => {
                  const geomKind =
                    item.signature.surface_kind ??
                    item.signature.curve_kind ??
                    item.signature.kind;
                  const measureLabel =
                    item.signature.kind === "Face" ? "Area" : "Length";
                  const vecLabel =
                    item.signature.kind === "Face" ? "Normal" : "Axis";

                  return (
                    <div
                      key={`${item.signature.kind}-${item.index}-${item.short_label}`}
                      className="selection-card"
                    >
                      <div className="selection-card-header">
                        <span className="selection-label mono">
                          {item.short_label}
                        </span>
                        <span className="selection-kind-badge">
                          {item.signature.kind} · {geomKind}
                        </span>
                      </div>

                      <dl className="selection-grid">
                        <dt>{measureLabel}</dt>
                        <dd className="mono">{formatTopoMeasure(item)}</dd>

                        {item.signature.radius !== null && (
                          <>
                            <dt>Radius</dt>
                            <dd className="mono">
                              {item.signature.radius.toFixed(2)} mm
                            </dd>
                          </>
                        )}

                        {item.signature.normal_or_axis !== null && (
                          <>
                            <dt>{vecLabel}</dt>
                            <dd className="mono">
                              {formatVec3(item.signature.normal_or_axis)}
                            </dd>
                          </>
                        )}

                        <dt>Origin</dt>
                        <dd className="mono">
                          {item.topo_ref.stable_id.origin_feature}
                        </dd>
                      </dl>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </section>
      </div>
    </aside>
  );
}

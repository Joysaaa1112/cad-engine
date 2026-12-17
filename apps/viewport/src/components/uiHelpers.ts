import type {
  DecodedBodyMesh,
  FeatureEvalStatus,
  HoverInfoPayload,
  ParamDef,
  ParamUnit,
  SectionAxis,
  SectionPlaneState,
  TopoInspectItem,
  TopoKind,
} from "../protocol/types";
import type { ViewportBounds } from "../viewport/CadSceneController";

/** Formats a canonical {@link ParamUnit} into a compact CAD unit suffix. */
export function formatParamUnit(unit: ParamUnit): "" | "mm" | "deg" {
  switch (unit) {
    case "Millimeter":
      return "mm";
    case "Degree":
      return "deg";
    case "Unitless":
      return "";
  }
}

/** Sorts parameter entries deterministically by parameter name. */
export function sortParamEntries(
  params: Record<string, ParamDef>,
): Array<[string, ParamDef]> {
  return Object.entries(params).sort(([a], [b]) =>
    a < b ? -1 : a > b ? 1 : 0,
  );
}

const PLAIN_NUMBER_RE = /^[+-]?(?:\d+\.?\d*|\.\d+)$/;

/**
 * Parses a plain numeric literal string for slider binding.
 * Returns `null` for symbolic/algebraic expressions so UI never evaluates math locally.
 */
export function parseNumericExpression(expression: string): number | null {
  const trimmed = expression.trim();
  if (!PLAIN_NUMBER_RE.test(trimmed)) {
    return null;
  }
  const value = Number(trimmed);
  return Number.isFinite(value) ? value : null;
}

function computeNiceStep(span: number, targetSteps = 200): number {
  if (!Number.isFinite(span) || span <= 0) {
    return 0.1;
  }
  const raw = span / targetSteps;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const norm = raw / mag;
  const mult = norm <= 1.5 ? 1 : norm <= 3.5 ? 2 : norm <= 7.5 ? 5 : 10;
  return Number((mult * mag).toPrecision(6));
}

/**
 * Derives a smooth interactive slider `[min, max, step]` range bracketing
 * `value` while preserving responsive adjustment across positive, zero, and negative domains.
 */
export function computeSliderRange(
  value: number,
  _unit: ParamUnit,
): { min: number; max: number; step: number } {
  if (!Number.isFinite(value) || value === 0) {
    return { min: -10, max: 10, step: 0.1 };
  }

  let min: number;
  let max: number;
  if (value > 0) {
    min =
      value >= 0.1
        ? Math.max(0.1, value * 0.25)
        : Math.max(0.001, value * 0.25);
    max = Math.max(10, value * 2.5);
  } else {
    max =
      value <= -0.1
        ? Math.min(-0.1, value * 0.25)
        : Math.min(-0.001, value * 0.25);
    min = Math.min(-10, value * 2.5);
  }

  const roundedMin = Number(min.toPrecision(6));
  const roundedMax = Number(max.toPrecision(6));
  return {
    min: roundedMin,
    max: roundedMax,
    step: computeNiceStep(roundedMax - roundedMin, 200),
  };
}

/** Formats a slider number cleanly according to `step` precision without IEEE float noise. */
export function formatNumericForExpr(value: number, step: number): string {
  if (!Number.isFinite(value)) {
    return "0";
  }
  const safeStep = Number.isFinite(step) && step > 0 ? step : 0.1;
  const decimals = Math.min(
    6,
    Math.max(0, Math.ceil(-Math.log10(safeStep)) + 1),
  );
  const cleaned = Number(value.toFixed(decimals));
  return Object.is(cleaned, -0) ? "0" : String(cleaned);
}

export interface KeyedDebouncer<T> {
  schedule: (key: string, value: T) => void;
  flush: (key: string) => void;
  cancel: (key: string) => void;
  dispose: () => void;
}

/** Creates a per-key debounced dispatcher for smooth multi-parameter slider dragging. */
export function createKeyedDebouncer<T>(
  delayMs: number,
  onFlush: (key: string, value: T) => void,
): KeyedDebouncer<T> {
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  const pendingValues = new Map<string, T>();

  const cancel = (key: string) => {
    const existing = timers.get(key);
    if (existing !== undefined) {
      globalThis.clearTimeout(existing);
      timers.delete(key);
    }
    pendingValues.delete(key);
  };

  const flush = (key: string) => {
    if (!pendingValues.has(key)) {
      return;
    }
    const value = pendingValues.get(key) as T;
    cancel(key);
    onFlush(key, value);
  };

  const schedule = (key: string, value: T) => {
    cancel(key);
    pendingValues.set(key, value);
    const timer = globalThis.setTimeout(() => {
      timers.delete(key);
      pendingValues.delete(key);
      onFlush(key, value);
    }, delayMs);
    timers.set(key, timer);
  };

  const dispose = () => {
    for (const timer of timers.values()) {
      globalThis.clearTimeout(timer);
    }
    timers.clear();
    pendingValues.clear();
  };

  return { schedule, flush, cancel, dispose };
}

/** Maps daemon `selection_state` items into `CadSceneController` highlight sets. */
export function buildSelectionHighlightKeys(
  items: TopoInspectItem[],
  bodyNames: string[],
  selectionBodies?: string[],
): { selectedFaceKeys: Set<string>; selectedEdgeKeys: Set<string> } {
  const selectedFaceKeys = new Set<string>();
  const selectedEdgeKeys = new Set<string>();
  const fallbackPrefix = bodyNames.length === 1 ? bodyNames[0] : "*";

  for (let idx = 0; idx < items.length; idx++) {
    const item = items[idx];
    const attributedBody = selectionBodies?.[idx];
    const bodyPrefix =
      attributedBody !== undefined && attributedBody !== ""
        ? attributedBody
        : fallbackPrefix;
    const kind = item.signature.kind ?? item.topo_ref.fallback_hint?.kind;
    if (kind === "Face") {
      selectedFaceKeys.add(`${bodyPrefix}:Face:${item.index}`);
    } else if (kind === "Edge") {
      selectedEdgeKeys.add(`${bodyPrefix}:Edge:${item.index}`);
    }
  }

  return { selectedFaceKeys, selectedEdgeKeys };
}

/** Resolves the active `CadViewport` `hoverKey` from immediate local hit or server `hoverInfo`. */
export function buildHoverHighlightKey(
  localHover: { bodyName: string; kind: TopoKind; index: number } | null,
  hoverInfo: HoverInfoPayload | null,
): string | null {
  if (localHover !== null) {
    if (localHover.kind === "Vertex") {
      return null;
    }
    return `${localHover.bodyName}:${localHover.kind}:${localHover.index}`;
  }

  if (hoverInfo !== null && hoverInfo.item !== null) {
    const kind =
      hoverInfo.item.signature.kind ??
      hoverInfo.item.topo_ref.fallback_hint?.kind;
    if (kind === "Face" || kind === "Edge") {
      return `${hoverInfo.body}:${kind}:${hoverInfo.item.index}`;
    }
  }

  return null;
}

/** Extracts a concise human-readable error message from {@link FeatureEvalStatus}. */
export function formatFeatureError(status: FeatureEvalStatus): string | null {
  if (typeof status === "string") {
    return null;
  }
  if (status && typeof status === "object" && "Error" in status) {
    const inner = status.Error;
    if (typeof inner === "string") {
      return inner;
    }
    if (inner && typeof inner === "object") {
      const entries = Object.entries(inner as Record<string, unknown>);
      if (entries.length === 1) {
        const [variant, detail] = entries[0];
        if (typeof detail === "string") {
          return `${variant}: ${detail}`;
        }
        return `${variant}: ${JSON.stringify(detail)}`;
      }
      return JSON.stringify(inner);
    }
    return String(inner);
  }
  return null;
}

/** Sums body count, triangle count, and B-Rep edge segment count across active body meshes. */
export function countMeshStats(meshes: Record<string, DecodedBodyMesh>): {
  bodyCount: number;
  triangleCount: number;
  edgeSegmentCount: number;
} {
  let bodyCount = 0;
  let triangleCount = 0;
  let edgeSegmentCount = 0;

  for (const mesh of Object.values(meshes)) {
    bodyCount += 1;
    triangleCount += Math.floor(mesh.indexCount / 3);
    edgeSegmentCount += Math.floor(mesh.edgeVertexCount / 2);
  }

  return { bodyCount, triangleCount, edgeSegmentCount };
}

/** Computes bounded slider `[min, max, step]` along the active section clipping axis. */
export function getSectionAxisBounds(
  bounds: ViewportBounds | null,
  axis: SectionAxis,
): { min: number; max: number; step: number } {
  if (bounds === null) {
    return { min: -100, max: 100, step: 1 };
  }
  const axisIdx = axis === "x" ? 0 : axis === "y" ? 1 : 2;
  const rawMin = bounds.min[axisIdx];
  const rawMax = bounds.max[axisIdx];
  if (!Number.isFinite(rawMin) || !Number.isFinite(rawMax)) {
    return { min: -100, max: 100, step: 1 };
  }
  if (Math.abs(rawMax - rawMin) < 1e-6) {
    return { min: rawMin - 1, max: rawMax + 1, step: 0.05 };
  }
  return {
    min: rawMin,
    max: rawMax,
    step: computeNiceStep(rawMax - rawMin, 200),
  };
}

/** Clamps `sectionPlane.offset` into the active `bounds` range for `sectionPlane.axis`. */
export function clampSectionOffset(
  sectionPlane: SectionPlaneState,
  bounds: ViewportBounds | null,
): SectionPlaneState {
  const { min, max } = getSectionAxisBounds(bounds, sectionPlane.axis);
  const rawOffset = Number.isFinite(sectionPlane.offset)
    ? sectionPlane.offset
    : (min + max) * 0.5;
  const clampedOffset = Math.min(max, Math.max(min, rawOffset));
  if (clampedOffset === sectionPlane.offset) {
    return sectionPlane;
  }
  return {
    ...sectionPlane,
    offset: clampedOffset,
  };
}

/** Formats face area (`mm²`) or edge length (`mm`) for topological inspection readouts. */
export function formatTopoMeasure(item: TopoInspectItem): string {
  const val = item.signature.measure.toFixed(2);
  switch (item.signature.kind) {
    case "Face":
      return `${val} mm²`;
    case "Edge":
      return `${val} mm`;
    default:
      return val;
  }
}

/** Formats a 3D vector tuple to fixed 2-decimal engineering display. */
export function formatVec3(vec: [number, number, number]): string {
  return `(${vec[0].toFixed(2)}, ${vec[1].toFixed(2)}, ${vec[2].toFixed(2)})`;
}

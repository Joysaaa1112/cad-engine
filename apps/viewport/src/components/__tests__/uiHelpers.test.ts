import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  DecodedBodyMesh,
  HoverInfoPayload,
  TopoInspectItem,
} from "../../protocol/types";
import {
  extractDaemonParam,
  normalizeDaemonWsUrl,
  resolveDaemonUrl,
  resolveSyncDaemonUrl,
} from "../../protocol/daemonUrl";
import {
  buildHoverHighlightKey,
  buildSelectionHighlightKeys,
  clampSectionOffset,
  computeSliderRange,
  countMeshStats,
  createKeyedDebouncer,
  formatFeatureError,
  formatNumericForExpr,
  formatParamUnit,
  formatTopoMeasure,
  formatVec3,
  getSectionAxisBounds,
  parseNumericExpression,
  sortParamEntries,
} from "../uiHelpers";

function makeInspectItem(
  index: number,
  kind: "Face" | "Edge" | "Vertex",
  measure = 12.345,
): TopoInspectItem {
  return {
    index,
    short_label: `${kind[0]}${String(index).padStart(4, "0")}`,
    topo_ref: {
      part_id: "part_1",
      stable_id: {
        origin_feature: "ex1",
        role:
          kind === "Edge"
            ? { DerivedEdge: { face_a_hash: 1, face_b_hash: 2 } }
            : "TopCap",
        history_ops: [],
        disambiguator: 0,
      },
      fallback_hint: null,
      selector_origin: null,
    },
    signature: {
      kind,
      surface_kind: kind === "Face" ? "Plane" : null,
      curve_kind: kind === "Edge" ? "Line" : null,
      dihedral: kind === "Edge" ? "Convex" : null,
      normal_or_axis: [0, 0, 1],
      centroid: [1, 2, 3],
      measure,
      radius: null,
      bbox_min: [0, 0, 0],
      bbox_max: [10, 10, 10],
    },
  };
}

function makeMesh(indexCount: number, edgeVertexCount: number): DecodedBodyMesh {
  return {
    docId: "doc_1",
    bodyName: "body_0",
    docVersion: 1,
    vertexCount: indexCount,
    indexCount,
    faceRangeCount: 1,
    edgeCount: Math.floor(edgeVertexCount / 2),
    edgeVertexCount,
    positions: new Float32Array(indexCount * 3),
    normals: new Float32Array(indexCount * 3),
    faceIds: new Uint32Array(indexCount),
    indices: new Uint32Array(indexCount),
    edgePositions: new Float32Array(edgeVertexCount * 3),
    edgeIds: new Uint32Array(edgeVertexCount),
  };
}

describe("daemonUrl resolution and normalization", () => {
  it("normalizes http/https/ws schemes and appends /ws when path is missing", () => {
    expect(normalizeDaemonWsUrl("ws://127.0.0.1:8765/ws")).toBe(
      "ws://127.0.0.1:8765/ws",
    );
    expect(normalizeDaemonWsUrl("ws://127.0.0.1:8765")).toBe(
      "ws://127.0.0.1:8765/ws",
    );
    expect(normalizeDaemonWsUrl("http://127.0.0.1:9001")).toBe(
      "ws://127.0.0.1:9001/ws",
    );
    expect(normalizeDaemonWsUrl("http://localhost:9001/")).toBe(
      "ws://localhost:9001/ws",
    );
    expect(normalizeDaemonWsUrl("https://cad.local:8443")).toBe(
      "wss://cad.local:8443/ws",
    );
    expect(normalizeDaemonWsUrl("http://127.0.0.1:9001/custom-ws")).toBe(
      "ws://127.0.0.1:9001/custom-ws",
    );
    expect(normalizeDaemonWsUrl("127.0.0.1:9002")).toBe(
      "ws://127.0.0.1:9002/ws",
    );
    expect(normalizeDaemonWsUrl("   ")).toBeNull();
    expect(normalizeDaemonWsUrl("not a valid url ::::")).toBeNull();
  });

  it("extracts ?daemon= query param and prioritizes query -> Tauri invoke -> default", async () => {
    expect(extractDaemonParam("?foo=1&daemon=http://127.0.0.1:9123")).toBe(
      "ws://127.0.0.1:9123/ws",
    );
    expect(extractDaemonParam("?foo=1")).toBeNull();

    // Sync fast-path returns ?daemon= immediately, or default when outside Tauri
    expect(resolveSyncDaemonUrl("?daemon=http://127.0.0.1:9123", false)).toBe(
      "ws://127.0.0.1:9123/ws",
    );
    expect(resolveSyncDaemonUrl("", false)).toBe("ws://127.0.0.1:8765/ws");
    expect(resolveSyncDaemonUrl("", true)).toBeNull();

    // Async resolution priority
    const invokeSpy = vi.fn(async () => "http://127.0.0.1:9876");
    await expect(
      resolveDaemonUrl({
        search: "?daemon=ws://127.0.0.1:9123",
        isTauri: true,
        invokeTauri: invokeSpy,
      }),
    ).resolves.toBe("ws://127.0.0.1:9123/ws");
    expect(invokeSpy).not.toHaveBeenCalled();

    await expect(
      resolveDaemonUrl({
        search: "",
        isTauri: true,
        invokeTauri: invokeSpy,
      }),
    ).resolves.toBe("ws://127.0.0.1:9876/ws");
    expect(invokeSpy).toHaveBeenCalledWith("get_daemon_url");

    // Safely falls back if Tauri invoke fails
    await expect(
      resolveDaemonUrl({
        search: "",
        isTauri: true,
        invokeTauri: async () => {
          throw new Error("IPC error");
        },
      }),
    ).resolves.toBe("ws://127.0.0.1:8765/ws");

    await expect(
      resolveDaemonUrl({
        search: "",
        isTauri: false,
      }),
    ).resolves.toBe("ws://127.0.0.1:8765/ws");
  });
});

describe("parameter parsing, formatting, and dynamic slider ranges", () => {
  it("formats engineering units and sorts parameter entries deterministically", () => {
    expect(formatParamUnit("Millimeter")).toBe("mm");
    expect(formatParamUnit("Degree")).toBe("deg");
    expect(formatParamUnit("Unitless")).toBe("");

    const sorted = sortParamEntries({
      width: { expression: "60", unit: "Millimeter" },
      angle: { expression: "45", unit: "Degree" },
      depth: { expression: "20", unit: "Millimeter" },
    });
    expect(sorted.map(([k]) => k)).toEqual(["angle", "depth", "width"]);
  });

  it("parses plain numeric literals and rejects symbolic expressions", () => {
    expect(parseNumericExpression("60")).toBe(60);
    expect(parseNumericExpression(" -12.5 ")).toBe(-12.5);
    expect(parseNumericExpression(".25")).toBe(0.25);
    expect(parseNumericExpression("0")).toBe(0);

    expect(parseNumericExpression("width * 2")).toBeNull();
    expect(parseNumericExpression("45 deg")).toBeNull();
    expect(parseNumericExpression("")).toBeNull();
    expect(parseNumericExpression("NaN")).toBeNull();
    expect(parseNumericExpression("Infinity")).toBeNull();
  });

  it("computes dynamic slider ranges bracketing positive, zero, and negative values", () => {
    const pos = computeSliderRange(60, "Millimeter");
    expect(pos.min).toBeCloseTo(15);
    expect(pos.max).toBeCloseTo(150);
    expect(pos.step).toBeGreaterThan(0);
    expect(60).toBeGreaterThanOrEqual(pos.min);
    expect(60).toBeLessThanOrEqual(pos.max);

    const small = computeSliderRange(0.2, "Millimeter");
    expect(small.min).toBeCloseTo(0.1);
    expect(small.max).toBeCloseTo(10);
    expect(small.step).toBeLessThanOrEqual(0.1);
    expect(0.2).toBeGreaterThanOrEqual(small.min);
    expect(0.2).toBeLessThanOrEqual(small.max);

    const zero = computeSliderRange(0, "Unitless");
    expect(zero.min).toBeLessThan(0);
    expect(zero.max).toBeGreaterThan(0);
    expect(zero.step).toBeGreaterThan(0);

    const neg = computeSliderRange(-20, "Millimeter");
    expect(neg.min).toBeCloseTo(-50);
    expect(neg.max).toBeCloseTo(-5);
    expect(-20).toBeGreaterThanOrEqual(neg.min);
    expect(-20).toBeLessThanOrEqual(neg.max);

    expect(formatNumericForExpr(15.0000000001, 0.5)).toBe("15");
    expect(formatNumericForExpr(12.25, 0.05)).toBe("12.25");
  });
});

describe("per-key debouncer", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("debounces updates per parameter key independently and supports cancel/dispose", () => {
    vi.useFakeTimers();
    const flushed: Array<[string, string]> = [];
    const debouncer = createKeyedDebouncer<string>(50, (key, val) => {
      flushed.push([key, val]);
    });

    debouncer.schedule("width", "61");
    vi.advanceTimersByTime(30);
    debouncer.schedule("width", "65");
    debouncer.schedule("height", "22");

    vi.advanceTimersByTime(25);
    expect(flushed).toEqual([]); // width reset to 50ms at t=30; height scheduled at t=30

    vi.advanceTimersByTime(25);
    expect(flushed).toEqual([
      ["width", "65"],
      ["height", "22"],
    ]);

    // Cancel prevents pending flush for that key only
    debouncer.schedule("width", "70");
    debouncer.schedule("height", "25");
    debouncer.cancel("width");
    vi.advanceTimersByTime(50);
    expect(flushed).toEqual([
      ["width", "65"],
      ["height", "22"],
      ["height", "25"],
    ]);

    // Flush dispatches pending value immediately without waiting for timer
    debouncer.schedule("width", "88");
    debouncer.flush("width");
    expect(flushed).toEqual([
      ["width", "65"],
      ["height", "22"],
      ["height", "25"],
      ["width", "88"],
    ]);
    vi.advanceTimersByTime(50);
    expect(flushed).toHaveLength(4);

    // Dispose cancels remaining timers
    debouncer.schedule("depth", "12");
    debouncer.dispose();
    vi.advanceTimersByTime(100);
    expect(flushed).toHaveLength(4);
  });
});

describe("highlight keys and formatting helpers", () => {
  it("builds CadSceneController-compatible selection and hover highlight keys", () => {
    const faceItem = makeInspectItem(2, "Face");
    const edgeItem = makeInspectItem(7, "Edge");
    const vertexItem = makeInspectItem(0, "Vertex");

    const single = buildSelectionHighlightKeys(
      [faceItem, edgeItem, vertexItem],
      ["body_0"],
    );
    expect(Array.from(single.selectedFaceKeys)).toEqual(["body_0:Face:2"]);
    expect(Array.from(single.selectedEdgeKeys)).toEqual(["body_0:Edge:7"]);

    const multi = buildSelectionHighlightKeys(
      [faceItem, edgeItem],
      ["body_0", "body_1"],
    );
    expect(Array.from(multi.selectedFaceKeys)).toEqual(["*:Face:2"]);
    expect(Array.from(multi.selectedEdgeKeys)).toEqual(["*:Edge:7"]);

    const attributed = buildSelectionHighlightKeys(
      [faceItem, edgeItem],
      ["body_0", "body_1"],
      ["body_1", "body_0"],
    );
    expect(Array.from(attributed.selectedFaceKeys)).toEqual(["body_1:Face:2"]);
    expect(Array.from(attributed.selectedEdgeKeys)).toEqual(["body_0:Edge:7"]);

    const partialMulti = buildSelectionHighlightKeys(
      [faceItem, edgeItem],
      ["body_0", "body_1"],
      ["body_1"],
    );
    expect(Array.from(partialMulti.selectedFaceKeys)).toEqual(["body_1:Face:2"]);
    expect(Array.from(partialMulti.selectedEdgeKeys)).toEqual(["*:Edge:7"]);

    const hoverInfo: HoverInfoPayload = {
      doc_id: "doc_1",
      body: "body_0",
      item: faceItem,
    };
    expect(
      buildHoverHighlightKey(
        { bodyName: "body_1", kind: "Edge", index: 4 },
        hoverInfo,
      ),
    ).toBe("body_1:Edge:4");
    expect(buildHoverHighlightKey(null, hoverInfo)).toBe("body_0:Face:2");
    expect(buildHoverHighlightKey(null, null)).toBeNull();
  });

  it("formats feature errors, mesh stats, section axis bounds, and topo measurements", () => {
    expect(formatFeatureError("Ok")).toBeNull();
    expect(formatFeatureError("Suppressed")).toBeNull();
    expect(formatFeatureError("RolledBack")).toBeNull();
    expect(formatFeatureError({ Error: "Zero radius" })).toBe("Zero radius");
    expect(
      formatFeatureError({ Error: { InvalidExpression: "bad syntax" } }),
    ).toBe("InvalidExpression: bad syntax");

    const stats = countMeshStats({
      body_0: makeMesh(12, 8),
      body_1: makeMesh(6, 4),
    });
    expect(stats).toEqual({
      bodyCount: 2,
      triangleCount: 6,
      edgeSegmentCount: 6,
    });

    expect(getSectionAxisBounds(null, "z")).toEqual({
      min: -100,
      max: 100,
      step: 1,
    });
    expect(
      getSectionAxisBounds(
        { min: [-20, 0, 5], max: [20, 40, 5] },
        "z",
      ),
    ).toEqual({ min: 4, max: 6, step: 0.05 });

    const yBounds = getSectionAxisBounds(
      { min: [-20, 0, 0], max: [20, 80, 10] },
      "y",
    );
    expect(yBounds.min).toBe(0);
    expect(yBounds.max).toBe(80);
    expect(yBounds.step).toBeGreaterThan(0);

    expect(formatTopoMeasure(makeInspectItem(0, "Face", 123.456))).toBe(
      "123.46 mm²",
    );
    expect(formatTopoMeasure(makeInspectItem(1, "Edge", 40))).toBe("40.00 mm");
    expect(formatVec3([1, -2.345, 0.5])).toBe("(1.00, -2.35, 0.50)");
  });

  it("clamps sectionPlane offset into active viewportBounds even when bounds exclude zero", () => {
    const positiveBounds = {
      min: [0, 0, 10] as [number, number, number],
      max: [20, 20, 50] as [number, number, number],
    };
    const initial = {
      enabled: true,
      axis: "z" as const,
      offset: 0,
      flipped: false,
    };
    expect(clampSectionOffset(initial, positiveBounds)).toEqual({
      enabled: true,
      axis: "z",
      offset: 10,
      flipped: false,
    });

    const negativeBounds = {
      min: [-50, -20, -40] as [number, number, number],
      max: [-10, 20, -5] as [number, number, number],
    };
    expect(
      clampSectionOffset(
        { enabled: true, axis: "x", offset: 0, flipped: true },
        negativeBounds,
      ),
    ).toEqual({
      enabled: true,
      axis: "x",
      offset: -10,
      flipped: true,
    });

    const inRange = {
      enabled: true,
      axis: "z" as const,
      offset: 25,
      flipped: false,
    };
    expect(clampSectionOffset(inRange, positiveBounds)).toBe(inRange);

    expect(
      clampSectionOffset(
        { enabled: true, axis: "z", offset: 150, flipped: false },
        null,
      ),
    ).toEqual({
      enabled: true,
      axis: "z",
      offset: 100,
      flipped: false,
    });
    expect(clampSectionOffset(initial, null)).toBe(initial);
  });
});

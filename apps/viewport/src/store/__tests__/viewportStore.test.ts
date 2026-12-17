import { afterEach, describe, expect, it, vi } from "vitest";
import { DaemonWsClient, type WebSocketLike } from "../../protocol/wsClient";
import type {
  DecodedBodyMesh,
  DocStatePayload,
  TopoInspectItem,
  WsServerMessage,
} from "../../protocol/types";
import {
  createViewportStoreActions,
  initialViewportState,
  viewportReducer,
} from "../viewportStore";

function makeMesh(docId: string, bodyName: string, docVersion = 1): DecodedBodyMesh {
  return {
    docId,
    bodyName,
    docVersion,
    vertexCount: 3,
    indexCount: 3,
    faceRangeCount: 1,
    edgeCount: 1,
    edgeVertexCount: 2,
    positions: new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]),
    normals: new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]),
    faceIds: new Uint32Array([0, 0, 0]),
    indices: new Uint32Array([0, 1, 2]),
    edgePositions: new Float32Array([0, 0, 0, 1, 0, 0]),
    edgeIds: new Uint32Array([0, 0]),
  };
}

function makeDocState(
  docId: string,
  version: number,
  bodies: string[],
  removedBodies: string[] = [],
): DocStatePayload {
  return {
    doc_id: docId,
    doc_name: `Doc ${docId}`,
    version,
    rollback_cursor: null,
    params: {
      params: {
        width: { expression: "60", unit: "Millimeter" },
      },
    },
    features: [
      {
        id: "sk1",
        name: "Sketch 1",
        kind_name: "Sketch",
        suppressed: false,
        status: "Ok",
      },
    ],
    bodies,
    removed_bodies: removedBodies,
  };
}

function makeTopoItem(index: number, kind: "Face" | "Edge" = "Edge"): TopoInspectItem {
  return {
    index,
    short_label: `${kind === "Edge" ? "E" : "F"}000${index}`,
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
      centroid: [5, 5, 10],
      measure: 10,
      radius: null,
      bbox_min: [0, 0, 10],
      bbox_max: [10, 10, 10],
    },
  };
}

class MockSocket implements WebSocketLike {
  binaryType = "blob";
  readyState = 0; // CONNECTING
  onopen: ((ev: unknown) => void) | null = null;
  onclose: ((ev: unknown) => void) | null = null;
  onerror: ((ev: unknown) => void) | null = null;
  onmessage: ((ev: { data: unknown }) => void) | null = null;
  sent: string[] = [];
  closed = false;

  send(data: string): void {
    this.sent.push(data);
  }

  close(): void {
    this.closed = true;
    this.readyState = 3;
  }

  triggerOpen(): void {
    this.readyState = 1;
    this.onopen?.({});
  }

  triggerClose(): void {
    this.readyState = 3;
    this.onclose?.({});
  }

  triggerMessage(data: unknown): void {
    this.onmessage?.({ data });
  }
}

describe("viewportReducer (multi-doc store)", () => {
  it("initializes with disconnected defaults", () => {
    const state = initialViewportState();
    expect(state.connectionStatus).toBe("disconnected");
    expect(state.docs).toEqual([]);
    expect(state.activeDocId).toBeNull();
    expect(state.docStates).toEqual({});
    expect(state.meshesByDoc).toEqual({});
    expect(state.selectionByDoc).toEqual({});
    expect(state.selectionBodiesByDoc).toEqual({});
    expect(state.hoverInfo).toBeNull();
    expect(state.sectionPlane).toEqual({
      enabled: false,
      axis: "z",
      offset: 0,
      flipped: false,
    });
    expect(state.lastError).toBeNull();
  });

  it("handles docs_list auto-selection, closed-doc cleanup, and active doc fallback", () => {
    let state = initialViewportState();

    // First docs_list selects first doc automatically
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "docs_list",
        docs: [
          { doc_id: "doc_a", name: "Part A", version: 1, feature_count: 2 },
          { doc_id: "doc_b", name: "Part B", version: 1, feature_count: 1 },
        ],
      },
    });
    expect(state.activeDocId).toBe("doc_a");

    // Populate caches for doc_a and doc_b
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: { type: "doc_state", ...makeDocState("doc_a", 1, ["body_0"]) },
    });
    state = viewportReducer(state, {
      type: "MESH_FRAME",
      mesh: makeMesh("doc_a", "body_0", 1),
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "selection_state",
        doc_id: "doc_a",
        items: [makeTopoItem(0)],
        bodies: ["body_0"],
      },
    });
    expect(state.selectionBodiesByDoc["doc_a"]).toEqual(["body_0"]);

    // Switch tab to doc_b and populate doc_b caches
    state = viewportReducer(state, { type: "SELECT_DOC_TAB", docId: "doc_b" });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: { type: "doc_state", ...makeDocState("doc_b", 1, ["body_0", "body_1"]) },
    });
    state = viewportReducer(state, {
      type: "MESH_FRAME",
      mesh: makeMesh("doc_b", "body_0", 1),
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "selection_state",
        doc_id: "doc_b",
        items: [makeTopoItem(1, "Face"), makeTopoItem(2, "Edge")],
        bodies: ["body_1", "body_0"],
      },
    });
    expect(state.selectionBodiesByDoc["doc_b"]).toEqual(["body_1", "body_0"]);

    // Close doc_b (active) -> falls back to doc_a and deletes doc_b caches
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "docs_list",
        docs: [{ doc_id: "doc_a", name: "Part A", version: 1, feature_count: 2 }],
      },
    });
    expect(state.activeDocId).toBe("doc_a");
    expect(state.docStates["doc_b"]).toBeUndefined();
    expect(state.meshesByDoc["doc_b"]).toBeUndefined();
    expect(state.selectionByDoc["doc_b"]).toBeUndefined();
    expect(state.selectionBodiesByDoc["doc_b"]).toBeUndefined();
    expect(state.meshesByDoc["doc_a"]["body_0"]).toBeDefined();

    // Close remaining doc -> activeDocId becomes null and all caches removed
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: { type: "docs_list", docs: [] },
    });
    expect(state.activeDocId).toBeNull();
    expect(state.docStates).toEqual({});
    expect(state.meshesByDoc).toEqual({});
    expect(state.selectionByDoc).toEqual({});
    expect(state.selectionBodiesByDoc).toEqual({});
  });

  it("ignores stale binary frames and state messages from non-active or unsubscribed docs", () => {
    let state = initialViewportState();

    // Unsubscribed (activeDocId === null): discard binary/state messages
    state = viewportReducer(state, {
      type: "MESH_FRAME",
      mesh: makeMesh("doc_a", "body_0", 1),
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: { type: "doc_state", ...makeDocState("doc_a", 1, ["body_0"]) },
    });
    expect(state.meshesByDoc).toEqual({});
    expect(state.docStates).toEqual({});

    // Active doc is doc_a
    state = viewportReducer(state, { type: "SELECT_DOC_TAB", docId: "doc_a" });

    // Stale binary frame, doc_state, selection_state, and hover_info for doc_b are ignored
    state = viewportReducer(state, {
      type: "MESH_FRAME",
      mesh: makeMesh("doc_b", "body_0", 3),
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: { type: "doc_state", ...makeDocState("doc_b", 3, ["body_0"]) },
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "selection_state",
        doc_id: "doc_b",
        items: [makeTopoItem(2)],
      },
    });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "hover_info",
        doc_id: "doc_b",
        body: "body_0",
        item: makeTopoItem(1),
      },
    });

    expect(state.meshesByDoc["doc_b"]).toBeUndefined();
    expect(state.docStates["doc_b"]).toBeUndefined();
    expect(state.selectionByDoc["doc_b"]).toBeUndefined();
    expect(state.hoverInfo).toBeNull();
  });

  it("prunes removed_bodies and unlisted bodies on doc_state while preserving unchanged bodies", () => {
    let state = initialViewportState();
    state = viewportReducer(state, { type: "SELECT_DOC_TAB", docId: "doc_a" });

    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "doc_state",
        ...makeDocState("doc_a", 1, ["body_0", "body_1", "body_stale"]),
      },
    });
    const body0V1 = makeMesh("doc_a", "body_0", 1);
    const body1V1 = makeMesh("doc_a", "body_1", 1);
    const bodyStale = makeMesh("doc_a", "body_stale", 1);
    state = viewportReducer(state, { type: "MESH_FRAME", mesh: body0V1 });
    state = viewportReducer(state, { type: "MESH_FRAME", mesh: body1V1 });
    state = viewportReducer(state, { type: "MESH_FRAME", mesh: bodyStale });

    // Incremental update: body_1 removed, body_stale dropped from bodies, body_0 unchanged
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "doc_state",
        ...makeDocState("doc_a", 2, ["body_0", "body_2"], ["body_1"]),
      },
    });

    expect(state.meshesByDoc["doc_a"]["body_0"]).toBe(body0V1);
    expect(state.meshesByDoc["doc_a"]["body_1"]).toBeUndefined();
    expect(state.meshesByDoc["doc_a"]["body_stale"]).toBeUndefined();

    // Dirty body_2 frame arrives
    const body2V2 = makeMesh("doc_a", "body_2", 2);
    state = viewportReducer(state, { type: "MESH_FRAME", mesh: body2V2 });
    expect(state.meshesByDoc["doc_a"]["body_2"]).toBe(body2V2);
  });

  it("clears hoverInfo on tab switch and handles hover_info, sectionPlane, and error actions", () => {
    let state = initialViewportState();
    state = viewportReducer(state, { type: "SELECT_DOC_TAB", docId: "doc_a" });
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "hover_info",
        doc_id: "doc_a",
        body: "body_0",
        item: makeTopoItem(4, "Face"),
      },
    });
    expect(state.hoverInfo?.item?.index).toBe(4);

    // Switching tab clears hoverInfo
    state = viewportReducer(state, { type: "SELECT_DOC_TAB", docId: "doc_b" });
    expect(state.activeDocId).toBe("doc_b");
    expect(state.hoverInfo).toBeNull();

    // Empty hover_info sets hoverInfo back to null
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "hover_info",
        doc_id: "doc_b",
        body: "body_0",
        item: makeTopoItem(2, "Edge"),
      },
    });
    expect(state.hoverInfo?.item?.index).toBe(2);
    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "hover_info",
        doc_id: "doc_b",
        body: "body_0",
        item: null,
      },
    });
    expect(state.hoverInfo).toBeNull();

    // Section plane & error state
    state = viewportReducer(state, {
      type: "SET_SECTION_PLANE",
      patch: { enabled: true, axis: "y", offset: 12.5, flipped: true },
    });
    expect(state.sectionPlane).toEqual({
      enabled: true,
      axis: "y",
      offset: 12.5,
      flipped: true,
    });

    state = viewportReducer(state, {
      type: "SERVER_MESSAGE",
      message: {
        type: "error",
        code: "InvalidExpression",
        message: "bad syntax",
      },
    });
    expect(state.lastError).toEqual({
      code: "InvalidExpression",
      message: "bad syntax",
    });

    state = viewportReducer(state, { type: "CLEAR_ERROR" });
    expect(state.lastError).toBeNull();
  });

  it("updates activeDocIdRef synchronously in selectDocTab so immediate post-switch commands target the new doc", () => {
    const sockets: MockSocket[] = [];
    const client = new DaemonWsClient("ws://127.0.0.1:8765/ws", {
      createWebSocket: () => {
        const sock = new MockSocket();
        sockets.push(sock);
        return sock;
      },
    });
    client.connect();
    sockets[0].triggerOpen();

    const dispatch = vi.fn();
    const activeDocIdRef = { current: "doc_a" as string | null };
    const lastSubscribedRef = { current: "doc_a" as string | null };
    const actions = createViewportStoreActions(
      client,
      dispatch,
      activeDocIdRef,
      lastSubscribedRef,
    );

    actions.selectDocTab("doc_b");
    expect(activeDocIdRef.current).toBe("doc_b");
    expect(lastSubscribedRef.current).toBe("doc_b");
    expect(dispatch).toHaveBeenCalledWith({
      type: "SELECT_DOC_TAB",
      docId: "doc_b",
    });

    // Immediate commands before any React re-render MUST target doc_b, not doc_a
    actions.pick({ body: "body_1", kind: "Face", index: 0, append: false });
    actions.clearSelection();
    actions.setParam("width", "85");
    actions.setRollback("f1");
    actions.suppressFeature("f2", true);
    actions.undo();
    actions.redo();

    const parsed = sockets[0].sent.map((raw) => JSON.parse(raw));
    expect(parsed).toEqual([
      { type: "subscribe", doc_id: "doc_b" },
      {
        type: "pick",
        doc_id: "doc_b",
        body: "body_1",
        kind: "Face",
        index: 0,
        append: false,
      },
      { type: "clear_selection", doc_id: "doc_b" },
      { type: "set_param", doc_id: "doc_b", name: "width", expression: "85" },
      { type: "set_rollback", doc_id: "doc_b", cursor: "f1" },
      {
        type: "suppress_feature",
        doc_id: "doc_b",
        feature_id: "f2",
        suppressed: true,
      },
      { type: "undo", doc_id: "doc_b" },
      { type: "redo", doc_id: "doc_b" },
    ]);

    // Switching to null suppresses immediate commands synchronously
    const sentBeforeNull = sockets[0].sent.length;
    actions.selectDocTab(null);
    expect(activeDocIdRef.current).toBeNull();
    actions.pick({ body: "body_0", kind: "Edge", index: 1 });
    actions.undo();
    expect(sockets[0].sent.slice(sentBeforeNull).map((r) => JSON.parse(r))).toEqual([
      { type: "unsubscribe" },
    ]);

    client.disconnect();
  });
});

describe("DaemonWsClient", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("sets binaryType=arraybuffer, dispatches typed client commands, and re-subscribes across bounded backoff reconnects", () => {
    vi.useFakeTimers();
    const sockets: MockSocket[] = [];
    const statuses: string[] = [];
    const serverMessages: WsServerMessage[] = [];
    const meshes: DecodedBodyMesh[] = [];

    const client = new DaemonWsClient("ws://127.0.0.1:8765/ws", {
      createWebSocket: () => {
        const sock = new MockSocket();
        sockets.push(sock);
        return sock;
      },
    });
    client.on({
      onStatusChange: (s) => statuses.push(s),
      onServerMessage: (m) => serverMessages.push(m),
      onMeshFrame: (mesh) => meshes.push(mesh),
    });

    client.connect();
    expect(sockets).toHaveLength(1);
    expect(sockets[0].binaryType).toBe("arraybuffer");
    expect(statuses).toEqual(["connecting"]);

    // Subscribe called before open completes -> automatically sent on open
    client.subscribe("doc_a");
    sockets[0].triggerOpen();
    expect(statuses).toEqual(["connecting", "connected"]);
    expect(JSON.parse(sockets[0].sent[0])).toEqual({
      type: "subscribe",
      doc_id: "doc_a",
    });

    // Typed client commands serialize exact snake_case protocol messages
    client.listDocs();
    client.pick({
      docId: "doc_a",
      body: "body_0",
      kind: "Edge",
      index: 3,
      append: true,
      hover: false,
    });
    client.clearSelection("doc_a");
    client.setParam("doc_a", "width", "90");
    client.setRollback("doc_a", "ex1");
    client.suppressFeature("doc_a", "ch1", true);
    client.undo("doc_a");
    client.redo("doc_a");

    expect(sockets[0].sent.slice(1).map((raw) => JSON.parse(raw))).toEqual([
      { type: "list_docs" },
      {
        type: "pick",
        doc_id: "doc_a",
        body: "body_0",
        kind: "Edge",
        index: 3,
        append: true,
        hover: false,
      },
      { type: "clear_selection", doc_id: "doc_a" },
      { type: "set_param", doc_id: "doc_a", name: "width", expression: "90" },
      { type: "set_rollback", doc_id: "doc_a", cursor: "ex1" },
      {
        type: "suppress_feature",
        doc_id: "doc_a",
        feature_id: "ch1",
        suppressed: true,
      },
      { type: "undo", doc_id: "doc_a" },
      { type: "redo", doc_id: "doc_a" },
    ]);

    // Receives JSON text frame
    sockets[0].triggerMessage(
      JSON.stringify({ type: "docs_list", docs: [] }),
    );
    expect(serverMessages).toEqual([{ type: "docs_list", docs: [] }]);

    // Bounded reconnect backoff: 500ms -> 1000ms -> 2000ms -> 4000ms -> 4000ms
    const expectedDelays = [500, 1000, 2000, 4000, 4000];
    for (let i = 0; i < expectedDelays.length; i++) {
      const prevCount = sockets.length;
      sockets[sockets.length - 1].triggerClose();
      vi.advanceTimersByTime(expectedDelays[i] - 1);
      expect(sockets.length).toBe(prevCount);
      vi.advanceTimersByTime(1);
      expect(sockets.length).toBe(prevCount + 1);
    }

    // Reconnecting successfully re-subscribes to activeDocId automatically
    sockets[sockets.length - 1].triggerOpen();
    expect(JSON.parse(sockets[sockets.length - 1].sent[0])).toEqual({
      type: "subscribe",
      doc_id: "doc_a",
    });

    // Disconnect stops further reconnects
    client.disconnect();
    expect(sockets[sockets.length - 1].closed).toBe(true);
    const countAfterDisconnect = sockets.length;
    vi.advanceTimersByTime(10000);
    expect(sockets.length).toBe(countAfterDisconnect);
  });

  it("decodes binary CMESH1 frames, handles malformed frames safely, resets backoff after open, and honors unsubscribe", () => {
    vi.useFakeTimers();
    const sockets: MockSocket[] = [];
    const meshes: DecodedBodyMesh[] = [];
    const decodeErrors: Error[] = [];

    const client = new DaemonWsClient("ws://127.0.0.1:8765/ws", {
      createWebSocket: () => {
        const sock = new MockSocket();
        sockets.push(sock);
        return sock;
      },
    });
    client.on({
      onMeshFrame: (mesh) => meshes.push(mesh),
      onDecodeError: (err) => decodeErrors.push(err),
    });

    client.connect();
    sockets[0].triggerOpen();
    client.subscribe("doc_a");

    // Construct a minimal valid CMESH1 frame (1 vertex, 0 indices, 0 edge verts -> 28+20+7*4 = 76 bytes)
    const buf = new ArrayBuffer(48 + 7 * 4);
    const bytes = new Uint8Array(buf);
    const view = new DataView(buf);
    bytes.set(new TextEncoder().encode("CMSH"), 0);
    view.setUint32(4, 1, true);
    view.setBigUint64(8, 3n, true);
    view.setUint32(16, 2, true); // "d1"
    view.setUint32(20, 2, true); // "b1"
    bytes.set(new TextEncoder().encode("d1b1"), 24);
    view.setUint32(28, 1, true); // vertex_count
    view.setUint32(32, 0, true); // index_count
    view.setUint32(36, 0, true); // face_range_count
    view.setUint32(40, 0, true); // edge_count
    view.setUint32(44, 0, true); // edge_vertex_count
    view.setFloat32(48, 1.5, true);

    sockets[0].triggerMessage(buf);
    expect(meshes).toHaveLength(1);
    expect(meshes[0].docId).toBe("d1");
    expect(meshes[0].bodyName).toBe("b1");
    expect(meshes[0].docVersion).toBe(3);
    expect(meshes[0].positions[0]).toBeCloseTo(1.5);

    // Malformed binary and JSON frames trigger onDecodeError without crashing
    sockets[0].triggerMessage(new ArrayBuffer(8));
    sockets[0].triggerMessage("{not-json");
    expect(decodeErrors).toHaveLength(2);

    // Unsubscribe sends message and clears activeDocId for future reconnects
    client.unsubscribe();
    expect(JSON.parse(sockets[0].sent[sockets[0].sent.length - 1])).toEqual({
      type: "unsubscribe",
    });

    // Fail once (500ms), then open, then close again -> backoff resets to 500ms
    sockets[0].triggerClose();
    vi.advanceTimersByTime(500);
    expect(sockets).toHaveLength(2);
    sockets[1].triggerClose();
    vi.advanceTimersByTime(1000);
    expect(sockets).toHaveLength(3);
    sockets[2].triggerOpen();
    expect(sockets[2].sent).toEqual([]); // No re-subscribe after unsubscribe

    sockets[2].triggerClose();
    vi.advanceTimersByTime(499);
    expect(sockets).toHaveLength(3);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(4);

    client.disconnect();
  });
});

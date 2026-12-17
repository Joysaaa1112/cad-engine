import {
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  type Dispatch,
} from "react";
import type {
  ConnectionStatus,
  DecodedBodyMesh,
  DocStatePayload,
  DocSummary,
  HoverInfoPayload,
  PickParams,
  SectionPlaneState,
  TopoInspectItem,
  WsErrorPayload,
  WsServerMessage,
} from "../protocol/types";
import { DaemonWsClient } from "../protocol/wsClient";

/** Multi-document frontend store state synchronized with `cad-mcp`. */
export interface ViewportState {
  connectionStatus: ConnectionStatus;
  docs: DocSummary[];
  activeDocId: string | null;
  docStates: Record<string, DocStatePayload>;
  meshesByDoc: Record<string, Record<string, DecodedBodyMesh>>;
  selectionByDoc: Record<string, TopoInspectItem[]>;
  selectionBodiesByDoc: Record<string, string[]>;
  hoverInfo: HoverInfoPayload | null;
  sectionPlane: SectionPlaneState;
  lastError: WsErrorPayload | null;
}

/** Reducer actions driving {@link ViewportState} transitions. */
export type ViewportAction =
  | { type: "CONNECTION_STATUS"; status: ConnectionStatus }
  | { type: "SERVER_MESSAGE"; message: WsServerMessage }
  | { type: "MESH_FRAME"; mesh: DecodedBodyMesh }
  | { type: "SELECT_DOC_TAB"; docId: string | null }
  | { type: "SET_SECTION_PLANE"; patch: Partial<SectionPlaneState> }
  | { type: "CLEAR_ERROR" };

/** Public React store handle returned by {@link useViewportStore}. */
export interface ViewportStoreHandle {
  state: ViewportState;
  dispatch: Dispatch<ViewportAction>;
  wsClient: DaemonWsClient;
  selectDocTab: (docId: string | null) => void;
  setSectionPlane: (patch: Partial<SectionPlaneState>) => void;
  clearError: () => void;
  pick: (params: Omit<PickParams, "docId"> & { docId?: string }) => void;
  clearSelection: (docId?: string) => void;
  setParam: (name: string, expression: string, docId?: string) => void;
  setRollback: (cursor: string | null, docId?: string) => void;
  suppressFeature: (
    featureId: string,
    suppressed: boolean,
    docId?: string,
  ) => void;
  undo: (docId?: string) => void;
  redo: (docId?: string) => void;
  refreshDocs: () => void;
}

/** Returns the initial disconnected multi-document {@link ViewportState}. */
export function initialViewportState(): ViewportState {
  return {
    connectionStatus: "disconnected",
    docs: [],
    activeDocId: null,
    docStates: {},
    meshesByDoc: {},
    selectionByDoc: {},
    selectionBodiesByDoc: {},
    hoverInfo: null,
    sectionPlane: {
      enabled: false,
      axis: "z",
      offset: 0,
      flipped: false,
    },
    lastError: null,
  };
}

function pruneRecordByIds<T>(
  record: Record<string, T>,
  validIds: Set<string>,
): Record<string, T> {
  const next: Record<string, T> = {};
  for (const [id, value] of Object.entries(record)) {
    if (validIds.has(id)) {
      next[id] = value;
    }
  }
  return next;
}

function pruneBodiesForDoc(
  meshesByDoc: Record<string, Record<string, DecodedBodyMesh>>,
  docId: string,
  bodies: string[],
  removedBodies: string[],
): Record<string, Record<string, DecodedBodyMesh>> {
  const existingBodies = meshesByDoc[docId];
  if (!existingBodies) {
    return meshesByDoc;
  }

  const keepBodies = new Set(bodies);
  for (const removed of removedBodies) {
    keepBodies.delete(removed);
  }

  const nextBodies: Record<string, DecodedBodyMesh> = {};
  let changed = false;
  for (const [bodyName, mesh] of Object.entries(existingBodies)) {
    if (keepBodies.has(bodyName)) {
      nextBodies[bodyName] = mesh;
    } else {
      changed = true;
    }
  }

  if (!changed) {
    return meshesByDoc;
  }
  return {
    ...meshesByDoc,
    [docId]: nextBodies,
  };
}

function handleServerMessage(
  state: ViewportState,
  message: WsServerMessage,
): ViewportState {
  switch (message.type) {
    case "docs_list": {
      const validIds = new Set(message.docs.map((doc) => doc.doc_id));
      const nextActiveDocId =
        state.activeDocId !== null && validIds.has(state.activeDocId)
          ? state.activeDocId
          : (message.docs[0]?.doc_id ?? null);
      return {
        ...state,
        docs: message.docs,
        activeDocId: nextActiveDocId,
        docStates: pruneRecordByIds(state.docStates, validIds),
        meshesByDoc: pruneRecordByIds(state.meshesByDoc, validIds),
        selectionByDoc: pruneRecordByIds(state.selectionByDoc, validIds),
        selectionBodiesByDoc: pruneRecordByIds(
          state.selectionBodiesByDoc,
          validIds,
        ),
        hoverInfo:
          nextActiveDocId === state.activeDocId ? state.hoverInfo : null,
      };
    }

    case "doc_state": {
      if (state.activeDocId === null || message.doc_id !== state.activeDocId) {
        return state;
      }
      const { type: _msgType, ...payload } = message;
      return {
        ...state,
        docStates: {
          ...state.docStates,
          [message.doc_id]: payload,
        },
        meshesByDoc: pruneBodiesForDoc(
          state.meshesByDoc,
          message.doc_id,
          message.bodies,
          message.removed_bodies,
        ),
      };
    }

    case "selection_state": {
      if (state.activeDocId === null || message.doc_id !== state.activeDocId) {
        return state;
      }
      return {
        ...state,
        selectionByDoc: {
          ...state.selectionByDoc,
          [message.doc_id]: message.items,
        },
        selectionBodiesByDoc: {
          ...state.selectionBodiesByDoc,
          [message.doc_id]: message.bodies ?? [],
        },
      };
    }

    case "hover_info": {
      if (state.activeDocId === null || message.doc_id !== state.activeDocId) {
        return state;
      }
      return {
        ...state,
        hoverInfo:
          message.item === null
            ? null
            : {
                doc_id: message.doc_id,
                body: message.body,
                item: message.item,
              },
      };
    }

    case "error":
      return {
        ...state,
        lastError: { code: message.code, message: message.message },
      };
  }
}

/**
 * Pure state reducer enforcing strict multi-document isolation, body pruning,
 * and tab-switch cleanup.
 */
export function viewportReducer(
  state: ViewportState,
  action: ViewportAction,
): ViewportState {
  switch (action.type) {
    case "CONNECTION_STATUS":
      return {
        ...state,
        connectionStatus: action.status,
      };

    case "SERVER_MESSAGE":
      return handleServerMessage(state, action.message);

    case "MESH_FRAME": {
      if (
        state.activeDocId === null ||
        action.mesh.docId !== state.activeDocId
      ) {
        return state;
      }
      const docMeshes = state.meshesByDoc[action.mesh.docId] ?? {};
      return {
        ...state,
        meshesByDoc: {
          ...state.meshesByDoc,
          [action.mesh.docId]: {
            ...docMeshes,
            [action.mesh.bodyName]: action.mesh,
          },
        },
      };
    }

    case "SELECT_DOC_TAB":
      return {
        ...state,
        activeDocId: action.docId,
        hoverInfo: null,
      };

    case "SET_SECTION_PLANE":
      return {
        ...state,
        sectionPlane: {
          ...state.sectionPlane,
          ...action.patch,
        },
      };

    case "CLEAR_ERROR":
      return {
        ...state,
        lastError: null,
      };
  }
}

/** Mutable string reference compatible with React `useRef<string | null>`. */
export interface DocIdRef {
  current: string | null;
}

/**
 * Builds synchronous tab-switching and document-targeted command dispatchers.
 *
 * Updates `activeDocIdRef` synchronously inside `selectDocTab` so commands issued
 * immediately after a tab switch never target the prior document.
 */
export function createViewportStoreActions(
  client: DaemonWsClient,
  dispatch: Dispatch<ViewportAction>,
  activeDocIdRef: DocIdRef,
  lastSubscribedRef: DocIdRef,
): Pick<
  ViewportStoreHandle,
  | "selectDocTab"
  | "pick"
  | "clearSelection"
  | "setParam"
  | "setRollback"
  | "suppressFeature"
  | "undo"
  | "redo"
  | "refreshDocs"
> {
  return {
    selectDocTab: (docId: string | null) => {
      activeDocIdRef.current = docId;
      dispatch({ type: "SELECT_DOC_TAB", docId });
      if (docId !== null && docId !== lastSubscribedRef.current) {
        lastSubscribedRef.current = docId;
        client.subscribe(docId);
      } else if (docId === null && lastSubscribedRef.current !== null) {
        lastSubscribedRef.current = null;
        client.unsubscribe();
      }
    },
    pick: (params: Omit<PickParams, "docId"> & { docId?: string }) => {
      const targetDocId = params.docId ?? activeDocIdRef.current;
      if (targetDocId === null) {
        return;
      }
      client.pick({ ...params, docId: targetDocId });
    },
    clearSelection: (docId?: string) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.clearSelection(targetDocId);
      }
    },
    setParam: (name: string, expression: string, docId?: string) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.setParam(targetDocId, name, expression);
      }
    },
    setRollback: (cursor: string | null, docId?: string) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.setRollback(targetDocId, cursor);
      }
    },
    suppressFeature: (
      featureId: string,
      suppressed: boolean,
      docId?: string,
    ) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.suppressFeature(targetDocId, featureId, suppressed);
      }
    },
    undo: (docId?: string) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.undo(targetDocId);
      }
    },
    redo: (docId?: string) => {
      const targetDocId = docId ?? activeDocIdRef.current;
      if (targetDocId !== null) {
        client.redo(targetDocId);
      }
    },
    refreshDocs: () => {
      client.listDocs();
    },
  };
}

/**
 * React hook connecting {@link viewportReducer} to a live {@link DaemonWsClient}.
 *
 * Automatically connects, requests `docs_list` upon opening, and synchronizes
 * `subscribe(activeDocId)` / `unsubscribe()` across document tab switches.
 */
export function useViewportStore(
  wsClient?: DaemonWsClient,
  wsUrl?: string,
): ViewportStoreHandle {
  const client = useMemo(
    () => wsClient ?? new DaemonWsClient(wsUrl),
    [wsClient, wsUrl],
  );
  const [state, dispatch] = useReducer(
    viewportReducer,
    undefined,
    initialViewportState,
  );
  const lastSubscribedRef = useRef<string | null>(null);
  const activeDocIdRef = useRef<string | null>(state.activeDocId);
  activeDocIdRef.current = state.activeDocId;

  useEffect(() => {
    const unsubscribe = client.on({
      onStatusChange: (status) => {
        dispatch({ type: "CONNECTION_STATUS", status });
        if (status === "connected") {
          client.listDocs();
        }
      },
      onServerMessage: (message) => {
        dispatch({ type: "SERVER_MESSAGE", message });
      },
      onMeshFrame: (mesh) => {
        dispatch({ type: "MESH_FRAME", mesh });
      },
      onDecodeError: (error) => {
        dispatch({
          type: "SERVER_MESSAGE",
          message: {
            type: "error",
            code: "ProtocolDecodeError",
            message: error.message,
          },
        });
      },
    });

    client.connect();
    return () => {
      unsubscribe();
      client.disconnect();
      lastSubscribedRef.current = null;
    };
  }, [client]);

  useEffect(() => {
    if (state.activeDocId === lastSubscribedRef.current) {
      return;
    }
    lastSubscribedRef.current = state.activeDocId;
    if (state.activeDocId !== null) {
      client.subscribe(state.activeDocId);
    } else {
      client.unsubscribe();
    }
  }, [client, state.activeDocId]);

  const setSectionPlane = useCallback((patch: Partial<SectionPlaneState>) => {
    dispatch({ type: "SET_SECTION_PLANE", patch });
  }, []);

  const clearError = useCallback(() => {
    dispatch({ type: "CLEAR_ERROR" });
  }, []);

  const actions = useMemo(
    () =>
      createViewportStoreActions(
        client,
        dispatch,
        activeDocIdRef,
        lastSubscribedRef,
      ),
    [client],
  );

  return {
    state,
    dispatch,
    wsClient: client,
    setSectionPlane,
    clearError,
    ...actions,
  };
}

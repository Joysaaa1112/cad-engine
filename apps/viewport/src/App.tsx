import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DocumentTabs } from "./components/DocumentTabs";
import { FeatureTreePanel } from "./components/FeatureTreePanel";
import { InspectorPanel } from "./components/InspectorPanel";
import { StatusBar } from "./components/StatusBar";
import {
  buildHoverHighlightKey,
  buildSelectionHighlightKeys,
  clampSectionOffset,
} from "./components/uiHelpers";
import { resolveDaemonUrl, resolveSyncDaemonUrl } from "./protocol/daemonUrl";
import type {
  DecodedBodyMesh,
  HoverInfoPayload,
  TopoInspectItem,
  TopoKind,
} from "./protocol/types";
import { useViewportStore } from "./store/viewportStore";
import type { ViewportBounds } from "./viewport/CadSceneController";
import { CadViewport } from "./viewport/CadViewport";
import type { ViewPreset } from "./viewport/pickId";

const EMPTY_MESHES: Record<string, DecodedBodyMesh> = {};
const EMPTY_SELECTION: TopoInspectItem[] = [];
const EMPTY_SELECTION_BODIES: string[] = [];

interface LocalHoverHit {
  bodyName: string;
  kind: TopoKind;
  index: number;
}

interface ViewportWorkspaceProps {
  wsUrl: string;
}

function ViewportWorkspace({ wsUrl }: ViewportWorkspaceProps) {
  const {
    state,
    dispatch,
    selectDocTab,
    setSectionPlane,
    clearError,
    pick,
    clearSelection,
    setParam,
    setRollback,
    suppressFeature,
    undo,
    redo,
    refreshDocs,
  } = useViewportStore(undefined, wsUrl);

  const [viewPresetRequest, setViewPresetRequest] = useState<{
    preset: ViewPreset;
    seq: number;
  } | null>(null);
  const [viewportBounds, setViewportBounds] = useState<ViewportBounds | null>(
    null,
  );
  const [localHover, setLocalHover] = useState<LocalHoverHit | null>(null);

  const activeDocIdRef = useRef<string | null>(state.activeDocId);
  activeDocIdRef.current = state.activeDocId;

  useEffect(() => {
    setLocalHover(null);
  }, [state.activeDocId]);

  const handleSelectDocTab = useCallback(
    (docId: string | null) => {
      activeDocIdRef.current = docId;
      selectDocTab(docId);
    },
    [selectDocTab],
  );

  const activeDocState =
    state.activeDocId !== null
      ? (state.docStates[state.activeDocId] ?? null)
      : null;

  const activeMeshes =
    state.activeDocId !== null
      ? (state.meshesByDoc[state.activeDocId] ?? EMPTY_MESHES)
      : EMPTY_MESHES;

  const selectionItems =
    state.activeDocId !== null
      ? (state.selectionByDoc[state.activeDocId] ?? EMPTY_SELECTION)
      : EMPTY_SELECTION;

  const selectionBodies =
    state.activeDocId !== null
      ? (state.selectionBodiesByDoc[state.activeDocId] ?? EMPTY_SELECTION_BODIES)
      : EMPTY_SELECTION_BODIES;

  const activeBodyNames = useMemo(() => {
    if (activeDocState !== null && activeDocState.bodies.length > 0) {
      return activeDocState.bodies;
    }
    return Object.keys(activeMeshes);
  }, [activeDocState, activeMeshes]);

  const { selectedFaceKeys, selectedEdgeKeys } = useMemo(
    () =>
      buildSelectionHighlightKeys(
        selectionItems,
        activeBodyNames,
        selectionBodies,
      ),
    [selectionItems, activeBodyNames, selectionBodies],
  );

  const effectiveSectionPlane = useMemo(
    () => clampSectionOffset(state.sectionPlane, viewportBounds),
    [state.sectionPlane, viewportBounds],
  );

  const effectiveHoverInfo: HoverInfoPayload | null = useMemo(() => {
    if (
      localHover === null ||
      state.hoverInfo === null ||
      state.hoverInfo.doc_id !== state.activeDocId ||
      state.hoverInfo.item === null
    ) {
      return null;
    }
    if (
      state.hoverInfo.body !== localHover.bodyName ||
      state.hoverInfo.item.index !== localHover.index ||
      state.hoverInfo.item.signature.kind !== localHover.kind
    ) {
      return null;
    }
    return state.hoverInfo;
  }, [localHover, state.hoverInfo, state.activeDocId]);

  const hoverKey = useMemo(
    () => buildHoverHighlightKey(localHover, effectiveHoverInfo),
    [localHover, effectiveHoverInfo],
  );

  const handleViewPreset = useCallback((preset: ViewPreset) => {
    setViewPresetRequest((prev) => ({
      preset,
      seq: (prev?.seq ?? 0) + 1,
    }));
  }, []);

  const handleToggleSection = useCallback(() => {
    setSectionPlane({ enabled: !state.sectionPlane.enabled });
  }, [setSectionPlane, state.sectionPlane.enabled]);

  const handlePick = useCallback(
    (hit: {
      bodyName: string;
      kind: TopoKind;
      index: number;
      append: boolean;
    }) => {
      pick({
        body: hit.bodyName,
        kind: hit.kind,
        index: hit.index,
        append: hit.append,
        hover: false,
      });
    },
    [pick],
  );

  const handleHover = useCallback(
    (hit: LocalHoverHit | null) => {
      setLocalHover(hit);
      if (hit !== null) {
        pick({
          body: hit.bodyName,
          kind: hit.kind,
          index: hit.index,
          hover: true,
        });
      } else if (activeDocIdRef.current !== null) {
        dispatch({
          type: "SERVER_MESSAGE",
          message: {
            type: "hover_info",
            doc_id: activeDocIdRef.current,
            body: "",
            item: null,
          },
        });
      }
    },
    [dispatch, pick],
  );

  const handleClearSelection = useCallback(() => {
    clearSelection();
  }, [clearSelection]);

  const handleBoundsChange = useCallback((bounds: ViewportBounds | null) => {
    setViewportBounds(bounds);
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target;
      if (
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target instanceof HTMLSelectElement
      ) {
        return;
      }

      if (e.key === "Escape" && activeDocIdRef.current !== null) {
        clearSelection();
        return;
      }

      const mod = e.ctrlKey || e.metaKey;
      if (!mod || activeDocIdRef.current === null) {
        return;
      }
      if (e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) {
          redo();
        } else {
          undo();
        }
      } else if (e.key.toLowerCase() === "y") {
        e.preventDefault();
        redo();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [clearSelection, undo, redo]);

  const hasMeshes = Object.keys(activeMeshes).length > 0;

  return (
    <div className="cad-shell">
      <DocumentTabs
        connectionStatus={state.connectionStatus}
        docs={state.docs}
        activeDocId={state.activeDocId}
        sectionEnabled={effectiveSectionPlane.enabled}
        onSelectDoc={handleSelectDocTab}
        onRefreshDocs={refreshDocs}
        onUndo={() => undo()}
        onRedo={() => redo()}
        onViewPreset={handleViewPreset}
        onToggleSection={handleToggleSection}
      />

      <main className="cad-workspace">
        <FeatureTreePanel
          docState={activeDocState}
          onSuppressFeature={(featureId, suppressed) =>
            suppressFeature(featureId, suppressed)
          }
          onSetRollback={(cursor) => setRollback(cursor)}
        />

        <section className="viewport-stage" aria-label="3D CAD Viewport">
          <CadViewport
            activeDocId={state.activeDocId}
            meshes={activeMeshes}
            selectedFaceKeys={selectedFaceKeys}
            selectedEdgeKeys={selectedEdgeKeys}
            hoverKey={hoverKey}
            sectionPlane={effectiveSectionPlane}
            viewPresetRequest={viewPresetRequest}
            onPick={handlePick}
            onHover={handleHover}
            onClearSelection={handleClearSelection}
            onBoundsChange={handleBoundsChange}
          />

          {!hasMeshes && (
            <div className="viewport-overlay-hint">
              {state.activeDocId === null
                ? "No document selected"
                : "Document has no evaluated B-Rep solid bodies yet"}
            </div>
          )}
        </section>

        <InspectorPanel
          activeDocId={state.activeDocId}
          docState={activeDocState}
          selectionItems={selectionItems}
          sectionPlane={effectiveSectionPlane}
          viewportBounds={viewportBounds}
          lastError={state.lastError}
          onSetParam={(name, expr) => setParam(name, expr)}
          onSetSectionPlane={setSectionPlane}
          onClearSelection={() => clearSelection()}
          onClearError={clearError}
        />
      </main>

      <StatusBar
        activeDocId={state.activeDocId}
        meshes={activeMeshes}
        hoverInfo={effectiveHoverInfo}
        localHover={localHover}
        wsUrl={wsUrl}
      />
    </div>
  );
}

/** Root application resolving the daemon WebSocket endpoint before mounting the workspace. */
export function App() {
  const [wsUrl, setWsUrl] = useState<string | null>(() =>
    resolveSyncDaemonUrl(),
  );

  useEffect(() => {
    if (wsUrl !== null) {
      return;
    }
    let cancelled = false;
    void resolveDaemonUrl().then((resolved) => {
      if (!cancelled) {
        setWsUrl(resolved);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [wsUrl]);

  if (wsUrl === null) {
    return (
      <div className="cad-shell cad-shell--loading">
        <span>Connecting to CAD daemon…</span>
      </div>
    );
  }

  return <ViewportWorkspace wsUrl={wsUrl} />;
}

export default App;

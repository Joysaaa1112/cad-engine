import { useEffect, useRef, useState } from "react";
import type {
  DecodedBodyMesh,
  SectionPlaneState,
  TopoKind,
} from "../protocol/types";
import {
  CadSceneController,
  type ViewportBounds,
} from "./CadSceneController";
import { isClickGesture, type ViewPreset } from "./pickId";

const CLICK_DRAG_THRESHOLD_PX = 4;
const HOVER_THROTTLE_MS = 60;

/** Props for the interactive `+Z`-up Three.js B-Rep CAD viewport component. */
export interface CadViewportProps {
  activeDocId: string | null;
  meshes: Record<string, DecodedBodyMesh>;
  /** Keys formatted as `"${bodyName}:${faceIndex}"` (or `"${bodyName}:Face:${faceIndex}"`). */
  selectedFaceKeys: Set<string>;
  /** Keys formatted as `"${bodyName}:${edgeIndex}"` (or `"${bodyName}:Edge:${edgeIndex}"`). */
  selectedEdgeKeys: Set<string>;
  /** Key formatted as `"${bodyName}:${kind}:${index}"` or `"${bodyName}:${index}"`. */
  hoverKey: string | null;
  sectionPlane: SectionPlaneState;
  viewPresetRequest: { preset: ViewPreset; seq: number } | null;
  onPick: (hit: {
    bodyName: string;
    kind: TopoKind;
    index: number;
    append: boolean;
  }) => void;
  onHover: (
    hit: { bodyName: string; kind: TopoKind; index: number } | null,
  ) => void;
  onClearSelection: () => void;
  onBoundsChange?: (bounds: ViewportBounds | null) => void;
}

function boundsEqual(
  a: ViewportBounds | null,
  b: ViewportBounds | null,
): boolean {
  if (a === b) {
    return true;
  }
  if (a === null || b === null) {
    return false;
  }
  for (let i = 0; i < 3; i++) {
    if (a.min[i] !== b.min[i] || a.max[i] !== b.max[i]) {
      return false;
    }
  }
  return true;
}

/** Updates `lastBoundsRef` when `nextBounds` differs and returns whether a change occurred. */
export function syncBoundsState(
  lastBoundsRef: { current: ViewportBounds | null },
  nextBounds: ViewportBounds | null,
): boolean {
  if (!boundsEqual(lastBoundsRef.current, nextBounds)) {
    lastBoundsRef.current = nextBounds;
    return true;
  }
  return false;
}

/** Resets `lastHoverKeyRef` when `activeDocId` changes so identical hover keys re-emit. */
export function resetHoverOnTabSwitch(
  prevActiveDocIdRef: { current: string | null },
  lastHoverKeyRef: { current: string | null },
  activeDocId: string | null,
): boolean {
  if (prevActiveDocIdRef.current !== activeDocId) {
    prevActiveDocIdRef.current = activeDocId;
    lastHoverKeyRef.current = null;
    return true;
  }
  return false;
}

/**
 * Interactive 3D CAD viewport wrapping {@link CadSceneController} with
 * `4px`-threshold click vs orbit-drag discrimination and `~60ms` throttled hover picking.
 */
export function CadViewport({
  activeDocId,
  meshes,
  selectedFaceKeys,
  selectedEdgeKeys,
  hoverKey,
  sectionPlane,
  viewPresetRequest,
  onPick,
  onHover,
  onClearSelection,
  onBoundsChange,
}: CadViewportProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const controllerRef = useRef<CadSceneController | null>(null);
  const [webglError, setWebglError] = useState<string | null>(null);

  const onPickRef = useRef(onPick);
  onPickRef.current = onPick;
  const onHoverRef = useRef(onHover);
  onHoverRef.current = onHover;
  const onClearSelectionRef = useRef(onClearSelection);
  onClearSelectionRef.current = onClearSelection;
  const onBoundsChangeRef = useRef(onBoundsChange);
  onBoundsChangeRef.current = onBoundsChange;

  const latestPropsRef = useRef({
    activeDocId,
    meshes,
    selectedFaceKeys,
    selectedEdgeKeys,
    hoverKey,
    sectionPlane,
  });
  latestPropsRef.current = {
    activeDocId,
    meshes,
    selectedFaceKeys,
    selectedEdgeKeys,
    hoverKey,
    sectionPlane,
  };

  const lastBoundsRef = useRef<ViewportBounds | null>(null);
  const lastPresetSeqRef = useRef<number | null>(null);
  const pointerDownRef = useRef<{
    pointerId: number;
    downX: number;
    downY: number;
  } | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const pendingHoverPosRef = useRef<{ x: number; y: number } | null>(null);
  const lastHoverTimestampRef = useRef(0);
  const lastHoverKeyRef = useRef<string | null>(null);
  const prevActiveDocIdRef = useRef<string | null>(activeDocId);

  const cancelPendingHover = () => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
    pendingHoverPosRef.current = null;
  };

  const emitBoundsIfChanged = (bounds: ViewportBounds | null) => {
    if (syncBoundsState(lastBoundsRef, bounds)) {
      onBoundsChangeRef.current?.(bounds);
    }
  };

  useEffect(() => {
    const container = containerRef.current;
    if (container === null) {
      return;
    }

    let controller: CadSceneController;
    try {
      controller = new CadSceneController(container);
      setWebglError(null);
    } catch (err) {
      setWebglError(
        err instanceof Error ? err.message : "Failed to initialize WebGL viewport",
      );
      return;
    }

    controllerRef.current = controller;

    const initial = latestPropsRef.current;
    const bounds = controller.syncMeshes(initial.activeDocId, initial.meshes);
    controller.setHighlights(
      initial.selectedFaceKeys,
      initial.selectedEdgeKeys,
      initial.hoverKey,
    );
    controller.setSectionPlane(initial.sectionPlane);
    emitBoundsIfChanged(bounds);

    const resizeObserver = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const { width, height } = entry.contentRect;
        if (width > 0 && height > 0) {
          controller.resize(width, height);
        }
      }
    });
    resizeObserver.observe(container);

    return () => {
      cancelPendingHover();
      resizeObserver.disconnect();
      controller.dispose();
      controllerRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (resetHoverOnTabSwitch(prevActiveDocIdRef, lastHoverKeyRef, activeDocId)) {
      cancelPendingHover();
    }
    const controller = controllerRef.current;
    if (controller === null) {
      return;
    }
    const bounds = controller.syncMeshes(activeDocId, meshes);
    emitBoundsIfChanged(bounds);
  }, [activeDocId, meshes]);

  useEffect(() => {
    const controller = controllerRef.current;
    if (controller === null) {
      return;
    }
    controller.setHighlights(selectedFaceKeys, selectedEdgeKeys, hoverKey);
  }, [selectedFaceKeys, selectedEdgeKeys, hoverKey]);

  useEffect(() => {
    const controller = controllerRef.current;
    if (controller === null) {
      return;
    }
    controller.setSectionPlane(sectionPlane);
  }, [sectionPlane]);

  useEffect(() => {
    const controller = controllerRef.current;
    if (controller === null || viewPresetRequest === null) {
      return;
    }
    if (lastPresetSeqRef.current === viewPresetRequest.seq) {
      return;
    }
    lastPresetSeqRef.current = viewPresetRequest.seq;
    controller.applyViewPreset(viewPresetRequest.preset);
  }, [viewPresetRequest]);

  const flushHoverPick = () => {
    hoverTimerRef.current = null;
    const pos = pendingHoverPosRef.current;
    const controller = controllerRef.current;
    if (pos === null || controller === null) {
      return;
    }
    pendingHoverPosRef.current = null;
    lastHoverTimestampRef.current = performance.now();

    const hit = controller.pickAtClientPoint(pos.x, pos.y);
    const nextKey =
      hit !== null ? `${hit.bodyName}:${hit.kind}:${hit.index}` : null;
    if (nextKey !== lastHoverKeyRef.current) {
      lastHoverKeyRef.current = nextKey;
      onHoverRef.current(hit);
    }
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button === 0) {
      pointerDownRef.current = {
        pointerId: e.pointerId,
        downX: e.clientX,
        downY: e.clientY,
      };
    }
  };

  const handlePointerCancel = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerDownRef.current?.pointerId === e.pointerId) {
      pointerDownRef.current = null;
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    const down = pointerDownRef.current;
    if (down === null || down.pointerId !== e.pointerId || e.button !== 0) {
      return;
    }
    pointerDownRef.current = null;

    if (
      !isClickGesture(
        down.downX,
        down.downY,
        e.clientX,
        e.clientY,
        CLICK_DRAG_THRESHOLD_PX,
      )
    ) {
      return;
    }

    cancelPendingHover();
    const controller = controllerRef.current;
    if (controller === null) {
      return;
    }

    const hit = controller.pickAtClientPoint(e.clientX, e.clientY);
    if (hit !== null) {
      onPickRef.current({
        bodyName: hit.bodyName,
        kind: hit.kind,
        index: hit.index,
        append: e.shiftKey || e.ctrlKey,
      });
    } else if (!e.shiftKey && !e.ctrlKey) {
      onClearSelectionRef.current();
    }
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.buttons !== 0) {
      cancelPendingHover();
      return;
    }

    pendingHoverPosRef.current = { x: e.clientX, y: e.clientY };
    const elapsed = performance.now() - lastHoverTimestampRef.current;
    if (elapsed >= HOVER_THROTTLE_MS) {
      if (hoverTimerRef.current !== null) {
        window.clearTimeout(hoverTimerRef.current);
        hoverTimerRef.current = null;
      }
      flushHoverPick();
    } else if (hoverTimerRef.current === null) {
      hoverTimerRef.current = window.setTimeout(
        flushHoverPick,
        HOVER_THROTTLE_MS - elapsed,
      );
    }
  };

  const handlePointerLeave = () => {
    cancelPendingHover();
    if (lastHoverKeyRef.current !== null) {
      lastHoverKeyRef.current = null;
      onHoverRef.current(null);
    }
  };

  return (
    <div
      ref={containerRef}
      className="relative h-full w-full overflow-hidden select-none"
      style={{ touchAction: "none" }}
      onPointerDown={handlePointerDown}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerCancel}
      onPointerMove={handlePointerMove}
      onPointerLeave={handlePointerLeave}
      onContextMenu={(e) => e.preventDefault()}
    >
      {webglError !== null && (
        <div className="flex h-full w-full items-center justify-center bg-slate-100 p-4 text-sm text-red-700">
          WebGL viewport unavailable: {webglError}
        </div>
      )}
    </div>
  );
}

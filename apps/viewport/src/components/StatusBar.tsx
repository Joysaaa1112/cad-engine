import type {
  DecodedBodyMesh,
  HoverInfoPayload,
  TopoKind,
} from "../protocol/types";
import { countMeshStats, formatTopoMeasure } from "./uiHelpers";

export interface StatusBarProps {
  activeDocId: string | null;
  meshes: Record<string, DecodedBodyMesh>;
  hoverInfo: HoverInfoPayload | null;
  localHover: { bodyName: string; kind: TopoKind; index: number } | null;
  wsUrl: string;
}

/**
 * Bottom CAD status bar displaying live hovered B-Rep topology readout, active
 * document ID, triangle & edge-segment counts, and daemon WebSocket URL.
 */
export function StatusBar({
  activeDocId,
  meshes,
  hoverInfo,
  localHover,
  wsUrl,
}: StatusBarProps) {
  const stats = countMeshStats(meshes);
  const hoverItem = hoverInfo?.item ?? null;

  return (
    <footer className="statusbar" aria-label="Viewport status bar">
      <div className="statusbar-hover">
        {hoverItem !== null ? (
          <div className="hover-readout">
            <span className="hover-pill mono">{hoverItem.short_label}</span>
            <span className="hover-kind">
              {hoverItem.signature.kind}
              {(hoverItem.signature.surface_kind ??
                hoverItem.signature.curve_kind) !== null &&
                ` · ${hoverItem.signature.surface_kind ?? hoverItem.signature.curve_kind}`}
            </span>
            <span className="hover-metric mono">
              {formatTopoMeasure(hoverItem)}
            </span>
            {hoverItem.signature.radius !== null && (
              <span className="hover-metric mono">
                R {hoverItem.signature.radius.toFixed(2)} mm
              </span>
            )}
          </div>
        ) : localHover !== null ? (
          <div className="hover-readout">
            <span className="hover-pill mono">
              {localHover.kind} #{localHover.index}
            </span>
            <span className="hover-kind">{localHover.bodyName}</span>
          </div>
        ) : (
          <span className="hover-hint">
            Hover face/edge to inspect — Click to select, Shift+Click to append,
            Drag to orbit
          </span>
        )}
      </div>

      <div className="statusbar-metrics mono">
        <span>doc: {activeDocId ?? "—"}</span>
        <span>{stats.triangleCount.toLocaleString()} tris</span>
        <span>{stats.edgeSegmentCount.toLocaleString()} edges</span>
        <span className="statusbar-ws" title={wsUrl}>
          {wsUrl}
        </span>
      </div>
    </footer>
  );
}

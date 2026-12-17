/** Canonical engineering unit for a parametric expression. */
export type ParamUnit = "Millimeter" | "Degree" | "Unitless";

/** Named parametric expression and its engineering unit. */
export interface ParamDef {
  expression: string;
  unit: ParamUnit;
}

/** Ordered parameter dictionary stored on a CAD document. */
export interface ParamTable {
  params: Record<string, ParamDef>;
}

/** Evaluation status recorded for a feature node during rebuild. */
export type FeatureEvalStatus =
  | "Ok"
  | "Suppressed"
  | "RolledBack"
  | { Error: unknown };

/** Concise feature tree summary item pushed in `doc_state`. */
export interface TreeSummaryFeature {
  id: string;
  name: string;
  kind_name: string;
  suppressed: boolean;
  status: FeatureEvalStatus;
}

/** Lightweight per-document summary pushed in `docs_list`. */
export interface DocSummary {
  doc_id: string;
  name: string;
  version: number;
  feature_count: number;
}

/** Topological B-Rep entity classification. */
export type TopoKind = "Face" | "Edge" | "Vertex";

/** Analytic or freeform surface classification of a face. */
export type SurfaceKind =
  | "Plane"
  | "Cylinder"
  | "Cone"
  | "Sphere"
  | "Torus"
  | "BSpline"
  | "Other";

/** Analytic or freeform curve classification of an edge. */
export type CurveKind = "Line" | "Circle" | "Ellipse" | "BSpline" | "Other";

/** Dihedral convexity classification of an edge shared by adjacent faces. */
export type DihedralKind = "Convex" | "Concave" | "Smooth" | "Boundary";

/** Geometric fingerprint of a topological entity. */
export interface GeomSignature {
  kind: TopoKind;
  surface_kind: SurfaceKind | null;
  curve_kind: CurveKind | null;
  dihedral: DihedralKind | null;
  normal_or_axis: [number, number, number] | null;
  centroid: [number, number, number];
  measure: number;
  radius: number | null;
  bbox_min: [number, number, number];
  bbox_max: [number, number, number];
}

/** Lineage mutation kind recorded on a persistent topological name. */
export type HistoryOpKind = "Split" | "Merged" | "Trimmed";

/** Single topological lineage mutation applied by a downstream feature. */
export interface HistoryStep {
  feature_id: string;
  op: HistoryOpKind;
}

/** Origin role describing how a topological entity was created. */
export type TopoRole =
  | "TopCap"
  | "BottomCap"
  | { SideFace: { entity_id: number; seg_idx: number } }
  | "RevolveStartCap"
  | "RevolveEndCap"
  | { RevolveSideFace: { entity_id: number; seg_idx: number } }
  | { FilletFace: { edge_hash: number } }
  | { ChamferFace: { edge_hash: number } }
  | { BooleanFace: { source_feature: string; source_face_hash: number } }
  | { DerivedEdge: { face_a_hash: number; face_b_hash: number } }
  | { BoundaryEdge: { face_hash: number } }
  | { Imported: number };

/** Persistent topological name tracking origin, role, and lineage. */
export interface TopoName {
  origin_feature: string;
  role: TopoRole;
  history_ops: HistoryStep[];
  disambiguator: number;
}

/** Persistent topological reference stored inside feature parameters. */
export interface TopoRef {
  part_id: string;
  stable_id: TopoName;
  fallback_hint: GeomSignature | null;
  selector_origin: string | null;
}

/** Inspectable topological face or edge descriptor pushed by the daemon. */
export interface TopoInspectItem {
  index: number;
  topo_ref: TopoRef;
  signature: GeomSignature;
  short_label: string;
}

/** Payload for `docs_list` server messages. */
export interface DocsListPayload {
  docs: DocSummary[];
}

/** Payload for `doc_state` server messages. */
export interface DocStatePayload {
  doc_id: string;
  doc_name: string;
  version: number;
  rollback_cursor: string | null;
  params: ParamTable;
  features: TreeSummaryFeature[];
  bodies: string[];
  removed_bodies: string[];
}

/** Payload for `selection_state` server messages. */
export interface SelectionStatePayload {
  doc_id: string;
  items: TopoInspectItem[];
  bodies?: string[];
}

/** Payload for `hover_info` server messages. */
export interface HoverInfoPayload {
  doc_id: string;
  body: string;
  item: TopoInspectItem | null;
}

/** Payload for `error` server messages. */
export interface WsErrorPayload {
  code: string;
  message: string;
}

/** Daemon-to-client JSON WebSocket messages pushed over `/ws`. */
export type WsServerMessage =
  | ({ type: "docs_list" } & DocsListPayload)
  | ({ type: "doc_state" } & DocStatePayload)
  | ({ type: "selection_state" } & SelectionStatePayload)
  | ({ type: "hover_info" } & HoverInfoPayload)
  | ({ type: "error" } & WsErrorPayload);

/** Client-to-daemon JSON WebSocket commands sent over `/ws`. */
export type WsClientMessage =
  | { type: "list_docs" }
  | { type: "subscribe"; doc_id: string }
  | { type: "unsubscribe" }
  | {
      type: "pick";
      doc_id: string;
      body?: string | null;
      kind: TopoKind;
      index: number;
      append?: boolean;
      hover?: boolean;
    }
  | { type: "clear_selection"; doc_id: string }
  | { type: "set_param"; doc_id: string; name: string; expression: string }
  | { type: "set_rollback"; doc_id: string; cursor: string | null }
  | {
      type: "suppress_feature";
      doc_id: string;
      feature_id: string;
      suppressed: boolean;
    }
  | { type: "undo"; doc_id: string }
  | { type: "redo"; doc_id: string };

/** Arguments for issuing a `pick` command via {@link DaemonWsClient}. */
export interface PickParams {
  docId: string;
  body?: string | null;
  kind: TopoKind;
  index: number;
  append?: boolean;
  hover?: boolean;
}

/** Zero-copy decoded contents of a `CMESH1` binary viewport mesh frame. */
export interface DecodedBodyMesh {
  docId: string;
  bodyName: string;
  docVersion: number;
  vertexCount: number;
  indexCount: number;
  faceRangeCount: number;
  edgeCount: number;
  edgeVertexCount: number;
  positions: Float32Array;
  normals: Float32Array;
  faceIds: Uint32Array;
  indices: Uint32Array;
  edgePositions: Float32Array;
  edgeIds: Uint32Array;
}

/** WebSocket connection lifecycle state exposed to the UI. */
export type ConnectionStatus = "disconnected" | "connecting" | "connected";

/** Section clipping axis in right-handed +Z-up CAD coordinates. */
export type SectionAxis = "x" | "y" | "z";

/** Client-side section plane configuration for viewport clipping. */
export interface SectionPlaneState {
  enabled: boolean;
  axis: SectionAxis;
  offset: number;
  flipped: boolean;
}

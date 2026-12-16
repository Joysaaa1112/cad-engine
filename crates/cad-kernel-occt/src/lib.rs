use std::fmt;
use std::path::Path;

use cad_types::{
    CurveKind, DihedralKind, DistanceResult, EdgeHistoryEntry, EdgePolyline, FaceMeshRange,
    HistoryEntry, HistoryKind, HistoryReport, KernelError, KernelErrorCode, MassProperties,
    Plane3D, Profile2D, ProfileCurve2D, ProfileLoop2D, SurfaceKind, TessellatedMesh, TopoKind,
};
use cxx::UniquePtr;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub mod ffi;

/// Boolean operation kind between a base solid and a tool solid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum BooleanOp {
    Fuse,
    Cut,
    Common,
}

/// Topological provenance tag emitted by primary sweep features (`extrude_profile` / `revolve_profile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaceOriginTag {
    TopCap,
    BottomCap,
    Side { entity_id: u32, seg_idx: u32 },
    RevolveStartCap,
    RevolveEndCap,
    RevolveSide { entity_id: u32, seg_idx: u32 },
}

/// Mapping from a resulting 0-based face index to its sweep origin tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginFaceEntry {
    pub face_index: u32,
    pub tag: FaceOriginTag,
}

/// Analytic and bounding-box geometry summary of a B-Rep face.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceGeomInfo {
    pub face_index: u32,
    pub surface_kind: SurfaceKind,
    pub normal_or_axis: [f64; 3],
    pub has_normal_or_axis: bool,
    pub centroid: [f64; 3],
    pub area: f64,
    pub radius: Option<f64>,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

/// Analytic geometry, dihedral convexity, and face-adjacency summary of a B-Rep edge.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeGeomInfo {
    pub edge_index: u32,
    pub curve_kind: CurveKind,
    pub direction_or_axis: [f64; 3],
    pub has_direction: bool,
    pub midpoint: [f64; 3],
    pub length: f64,
    pub radius: Option<f64>,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
    pub dihedral: DihedralKind,
    pub adjacent_faces: Vec<u32>,
}

/// Complete face and edge inspection snapshot indexed to match `tessellate` and `HistoryReport`.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeTopologyInfo {
    pub faces: Vec<FaceGeomInfo>,
    pub edges: Vec<EdgeGeomInfo>,
}

/// Safe, exclusively-owned wrapper around an OpenCASCADE `TopoDS_Shape` across the C++ `cxx` FFI.
pub struct OcctShape {
    inner: UniquePtr<ffi::OcctShapeWrap>,
}

// SAFETY: `OcctShape` exclusively owns its `UniquePtr<OcctShapeWrap>` and no mutable OCCT
// builder state escapes the C++ shim boundary. Moving `OcctShape` between threads is safe;
// concurrent unsynchronized access is prevented by leaving `OcctShape` `!Sync`.
unsafe impl Send for OcctShape {}

impl fmt::Debug for OcctShape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OcctShape")
            .field("face_count", &self.face_count())
            .field("edge_count", &self.edge_count())
            .finish()
    }
}

impl OcctShape {
    /// Builds an axis-aligned box with dimensions `(dx, dy, dz)` in canonical millimeters.
    pub fn make_box(dx: f64, dy: f64, dz: f64) -> Result<Self, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let ptr = ffi::make_box(dx, dy, dz, &mut status);
        check_status(&status)?;
        wrap_ptr(ptr, "make_box returned a null shape")
    }

    /// Extrudes a planar 2D profile (with optional holes) along `plane.normal` by `depth` mm,
    /// returning the resulting solid and per-face `OriginFaceEntry` tags.
    pub fn extrude_profile(
        plane: &Plane3D,
        profile: &Profile2D,
        depth: f64,
        symmetric: bool,
        flip_direction: bool,
    ) -> Result<(Self, Vec<OriginFaceEntry>), KernelError> {
        let shim_plane = to_shim_plane(plane);
        let shim_profile = to_shim_profile(profile);
        let mut raw_origins = Vec::new();
        let mut status = ffi::ShimStatus::ok();
        let ptr = ffi::extrude_profile(
            &shim_plane,
            &shim_profile,
            depth,
            symmetric,
            flip_direction,
            &mut raw_origins,
            &mut status,
        );
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "extrude_profile returned a null shape")?;
        Ok((shape, map_origin_entries(raw_origins)))
    }

    /// Revolves a planar 2D profile around `(axis_origin, axis_dir)` by `angle_rad` radians,
    /// returning the resulting solid and per-face `OriginFaceEntry` tags.
    pub fn revolve_profile(
        plane: &Plane3D,
        profile: &Profile2D,
        axis_origin: [f64; 3],
        axis_dir: [f64; 3],
        angle_rad: f64,
    ) -> Result<(Self, Vec<OriginFaceEntry>), KernelError> {
        let shim_plane = to_shim_plane(plane);
        let shim_profile = to_shim_profile(profile);
        let mut raw_origins = Vec::new();
        let mut status = ffi::ShimStatus::ok();
        let ptr = ffi::revolve_profile(
            &shim_plane,
            &shim_profile,
            axis_origin,
            axis_dir,
            angle_rad,
            &mut raw_origins,
            &mut status,
        );
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "revolve_profile returned a null shape")?;
        Ok((shape, map_origin_entries(raw_origins)))
    }

    /// Executes a boolean operation (`Fuse`, `Cut`, or `Common`) between `self` (base) and `tool`,
    /// returning `(result, base_history, tool_history)`.
    pub fn boolean_op(
        &self,
        tool: &Self,
        op: BooleanOp,
    ) -> Result<(Self, HistoryReport, HistoryReport), KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_base = Vec::new();
        let mut raw_tool = Vec::new();
        let shim_op = match op {
            BooleanOp::Fuse => ffi::ShimBooleanOp::Fuse,
            BooleanOp::Cut => ffi::ShimBooleanOp::Cut,
            BooleanOp::Common => ffi::ShimBooleanOp::Common,
        };
        let ptr = ffi::boolean_op(
            self.inner_ref()?,
            tool.inner_ref()?,
            shim_op,
            &mut raw_base,
            &mut raw_tool,
            &mut status,
        );
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "boolean_op returned a null shape")?;
        Ok((
            shape,
            build_history_report(raw_base, Vec::new()),
            build_history_report(raw_tool, Vec::new()),
        ))
    }

    /// Applies a constant-radius fillet to all non-degenerated edges of the shape and returns
    /// the resulting shape paired with its face-evolution `HistoryReport`.
    pub fn fillet_all_edges(&self, radius: f64) -> Result<(Self, HistoryReport), KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_history = Vec::new();
        let ptr = ffi::fillet_all_edges(self.inner_ref()?, radius, &mut raw_history, &mut status);
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "fillet_all_edges returned a null shape")?;
        Ok((shape, build_history_report(raw_history, Vec::new())))
    }

    /// Applies a constant-radius fillet strictly to the selected 0-based `edge_indices` and returns
    /// the resulting shape along with face and edge evolution history.
    pub fn fillet_edges(
        &self,
        edge_indices: &[u32],
        radius: f64,
    ) -> Result<(Self, HistoryReport), KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_face_history = Vec::new();
        let mut raw_edge_history = Vec::new();
        let ptr = ffi::fillet_edges(
            self.inner_ref()?,
            edge_indices,
            radius,
            &mut raw_face_history,
            &mut raw_edge_history,
            &mut status,
        );
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "fillet_edges returned a null shape")?;
        Ok((
            shape,
            build_history_report(raw_face_history, raw_edge_history),
        ))
    }

    /// Applies a symmetric (`dist1 == dist2`) or asymmetric (`dist1 != dist2`) chamfer to the
    /// selected 0-based `edge_indices` and returns the resulting shape with face and edge history.
    pub fn chamfer_edges(
        &self,
        edge_indices: &[u32],
        dist1: f64,
        dist2: f64,
    ) -> Result<(Self, HistoryReport), KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_face_history = Vec::new();
        let mut raw_edge_history = Vec::new();
        let ptr = ffi::chamfer_edges(
            self.inner_ref()?,
            edge_indices,
            dist1,
            dist2,
            &mut raw_face_history,
            &mut raw_edge_history,
            &mut status,
        );
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "chamfer_edges returned a null shape")?;
        Ok((
            shape,
            build_history_report(raw_face_history, raw_edge_history),
        ))
    }

    /// Inspects analytic geometry, bounding boxes, normals, dihedral convexity, and adjacency
    /// for all faces and edges in canonical 0-based index order.
    pub fn inspect_topology(&self) -> Result<ShapeTopologyInfo, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw = ffi::ShimShapeTopologyInfo::default();
        ffi::inspect_topology(self.inner_ref()?, &mut raw, &mut status);
        check_status(&status)?;

        let faces = raw
            .faces
            .into_iter()
            .map(|f| FaceGeomInfo {
                face_index: f.face_index,
                surface_kind: map_surface_kind(f.surface_kind),
                normal_or_axis: f.normal_or_axis,
                has_normal_or_axis: f.has_normal_or_axis,
                centroid: f.centroid,
                area: f.area,
                radius: f.has_radius.then_some(f.radius),
                bbox_min: f.bbox_min,
                bbox_max: f.bbox_max,
            })
            .collect();

        let edges = raw
            .edges
            .into_iter()
            .map(|e| EdgeGeomInfo {
                edge_index: e.edge_index,
                curve_kind: map_curve_kind(e.curve_kind),
                direction_or_axis: e.direction_or_axis,
                has_direction: e.has_direction,
                midpoint: e.midpoint,
                length: e.length,
                radius: e.has_radius.then_some(e.radius),
                bbox_min: e.bbox_min,
                bbox_max: e.bbox_max,
                dihedral: map_dihedral_kind(e.dihedral),
                adjacent_faces: e.adjacent_faces,
            })
            .collect();

        Ok(ShapeTopologyInfo { faces, edges })
    }

    /// Computes solid volume, surface area, centroid, and exact bounding box in canonical mm units.
    pub fn mass_properties(&self) -> Result<MassProperties, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw = ffi::ShimMassProperties::default();
        ffi::mass_properties(self.inner_ref()?, &mut raw, &mut status);
        check_status(&status)?;
        Ok(MassProperties {
            volume_mm3: raw.volume_mm3,
            surface_area_mm2: raw.surface_area_mm2,
            centroid: raw.centroid,
            bbox_min: raw.bbox_min,
            bbox_max: raw.bbox_max,
        })
    }

    /// Computes minimum Euclidean distance and closest witness points between two sub-entities.
    pub fn measure_distance(
        &self,
        kind_a: TopoKind,
        idx_a: u32,
        kind_b: TopoKind,
        idx_b: u32,
    ) -> Result<DistanceResult, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw = ffi::ShimDistanceResult::default();
        ffi::measure_distance(
            self.inner_ref()?,
            to_shim_topo_kind(kind_a),
            idx_a,
            to_shim_topo_kind(kind_b),
            idx_b,
            &mut raw,
            &mut status,
        );
        check_status(&status)?;
        Ok(DistanceResult {
            distance_mm: raw.distance_mm,
            point_a: raw.point_a,
            point_b: raw.point_b,
        })
    }

    /// Tessellates the B-Rep shape into an indexed triangle mesh with per-face triangle ranges
    /// and sampled B-Rep edge polylines.
    pub fn tessellate(
        &self,
        linear_deflection: f64,
        angular_deflection_rad: f64,
    ) -> Result<TessellatedMesh, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_mesh = ffi::ShimMeshData::default();
        ffi::tessellate(
            self.inner_ref()?,
            linear_deflection,
            angular_deflection_rad,
            &mut raw_mesh,
            &mut status,
        );
        check_status(&status)?;

        let mesh = TessellatedMesh {
            positions: raw_mesh.positions,
            normals: raw_mesh.normals,
            indices: raw_mesh.indices,
            face_ranges: raw_mesh
                .face_ranges
                .into_iter()
                .map(|r| FaceMeshRange {
                    face_index: r.face_index,
                    start_tri: r.start_tri,
                    tri_count: r.tri_count,
                })
                .collect(),
            edge_polylines: raw_mesh
                .edge_polylines
                .into_iter()
                .map(|e| EdgePolyline {
                    edge_index: e.edge_index,
                    points: e.points,
                })
                .collect(),
        };
        mesh.validate_invariants()
            .map_err(|msg| KernelError::new(KernelErrorCode::OcctFailure, msg))?;
        Ok(mesh)
    }

    /// Exports the shape to a STEP file at `path` using millimeter (`MM`) units.
    pub fn export_step(&self, path: &Path) -> Result<(), KernelError> {
        let path_str = path_to_utf8(path)?;
        let mut status = ffi::ShimStatus::ok();
        ffi::export_step(self.inner_ref()?, path_str, &mut status);
        check_status(&status)
    }

    /// Imports a STEP file from `path` into an `OcctShape`.
    pub fn import_step(path: &Path) -> Result<Self, KernelError> {
        let path_str = path_to_utf8(path)?;
        let mut status = ffi::ShimStatus::ok();
        let ptr = ffi::import_step(path_str, &mut status);
        check_status(&status)?;
        wrap_ptr(ptr, "import_step returned a null shape")
    }

    /// Computes the solid volume of the shape in canonical cubic millimeters (`mm^3`).
    pub fn volume(&self) -> Result<f64, KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let vol = ffi::shape_volume(self.inner_ref()?, &mut status);
        check_status(&status)?;
        Ok(vol)
    }

    /// Returns the number of unique topological faces (`TopAbs_FACE`) in the shape.
    pub fn face_count(&self) -> usize {
        self.inner.as_ref().map_or(0, ffi::shape_face_count)
    }

    /// Returns the number of unique topological edges (`TopAbs_EDGE`) in the shape.
    pub fn edge_count(&self) -> usize {
        self.inner.as_ref().map_or(0, ffi::shape_edge_count)
    }

    fn inner_ref(&self) -> Result<&ffi::OcctShapeWrap, KernelError> {
        self.inner.as_ref().ok_or_else(|| {
            KernelError::new(
                KernelErrorCode::EmptyShape,
                "OcctShape holds a null internal pointer",
            )
        })
    }
}

fn wrap_ptr(
    ptr: UniquePtr<ffi::OcctShapeWrap>,
    null_message: &'static str,
) -> Result<OcctShape, KernelError> {
    if ptr.is_null() {
        return Err(KernelError::new(KernelErrorCode::EmptyShape, null_message));
    }
    Ok(OcctShape { inner: ptr })
}

fn path_to_utf8(path: &Path) -> Result<&str, KernelError> {
    path.to_str().ok_or_else(|| {
        KernelError::new(
            KernelErrorCode::InvalidInput,
            "file path contains non-UTF-8 characters",
        )
    })
}

fn check_status(status: &ffi::ShimStatus) -> Result<(), KernelError> {
    if status.code == ffi::ShimErrorCode::Ok {
        return Ok(());
    }
    let code = match status.code {
        ffi::ShimErrorCode::Ok => unreachable!(),
        ffi::ShimErrorCode::InvalidInput => KernelErrorCode::InvalidInput,
        ffi::ShimErrorCode::OcctFailure => KernelErrorCode::OcctFailure,
        ffi::ShimErrorCode::StdException => KernelErrorCode::StdException,
        ffi::ShimErrorCode::UnknownCppException => KernelErrorCode::UnknownCppException,
        ffi::ShimErrorCode::IoError => KernelErrorCode::IoError,
        ffi::ShimErrorCode::EmptyShape => KernelErrorCode::EmptyShape,
        _ => KernelErrorCode::UnknownCppException,
    };
    Err(KernelError::new(code, status.message.clone()))
}

fn to_shim_plane(plane: &Plane3D) -> ffi::ShimPlane3D {
    ffi::ShimPlane3D {
        origin: plane.origin,
        x_axis: plane.x_axis,
        y_axis: plane.y_axis,
        normal: plane.normal,
    }
}

fn to_shim_loop(loop2d: &ProfileLoop2D) -> ffi::ShimProfileLoop2D {
    ffi::ShimProfileLoop2D {
        curves: loop2d
            .curves
            .iter()
            .map(|c| match *c {
                ProfileCurve2D::Line {
                    p0,
                    p1,
                    entity_id,
                    seg_idx,
                } => ffi::ShimProfileCurve2D {
                    kind: ffi::ShimProfileCurveKind::Line,
                    p0,
                    p1,
                    center: [0.0, 0.0],
                    radius: 0.0,
                    start_angle: 0.0,
                    end_angle: 0.0,
                    ccw: true,
                    entity_id,
                    seg_idx,
                },
                ProfileCurve2D::Circle {
                    center,
                    radius,
                    entity_id,
                    seg_idx,
                } => ffi::ShimProfileCurve2D {
                    kind: ffi::ShimProfileCurveKind::Circle,
                    p0: [0.0, 0.0],
                    p1: [0.0, 0.0],
                    center,
                    radius,
                    start_angle: 0.0,
                    end_angle: 0.0,
                    ccw: true,
                    entity_id,
                    seg_idx,
                },
                ProfileCurve2D::Arc {
                    center,
                    radius,
                    start_angle,
                    end_angle,
                    ccw,
                    entity_id,
                    seg_idx,
                } => ffi::ShimProfileCurve2D {
                    kind: ffi::ShimProfileCurveKind::Arc,
                    p0: [0.0, 0.0],
                    p1: [0.0, 0.0],
                    center,
                    radius,
                    start_angle,
                    end_angle,
                    ccw,
                    entity_id,
                    seg_idx,
                },
            })
            .collect(),
    }
}

fn to_shim_profile(profile: &Profile2D) -> ffi::ShimProfile2D {
    ffi::ShimProfile2D {
        outer: to_shim_loop(&profile.outer),
        holes: profile.holes.iter().map(to_shim_loop).collect(),
    }
}

fn map_origin_entries(raw: Vec<ffi::ShimOriginFaceEntry>) -> Vec<OriginFaceEntry> {
    raw.into_iter()
        .map(|entry| {
            let tag = match entry.kind {
                ffi::ShimFaceOriginKind::TopCap => FaceOriginTag::TopCap,
                ffi::ShimFaceOriginKind::BottomCap => FaceOriginTag::BottomCap,
                ffi::ShimFaceOriginKind::Side => FaceOriginTag::Side {
                    entity_id: entry.entity_id,
                    seg_idx: entry.seg_idx,
                },
                ffi::ShimFaceOriginKind::RevolveStartCap => FaceOriginTag::RevolveStartCap,
                ffi::ShimFaceOriginKind::RevolveEndCap => FaceOriginTag::RevolveEndCap,
                ffi::ShimFaceOriginKind::RevolveSide => FaceOriginTag::RevolveSide {
                    entity_id: entry.entity_id,
                    seg_idx: entry.seg_idx,
                },
                _ => FaceOriginTag::Side {
                    entity_id: entry.entity_id,
                    seg_idx: entry.seg_idx,
                },
            };
            OriginFaceEntry {
                face_index: entry.face_index,
                tag,
            }
        })
        .collect()
}

fn build_history_report(
    raw_faces: Vec<ffi::ShimHistoryEntry>,
    raw_edges: Vec<ffi::ShimEdgeHistoryEntry>,
) -> HistoryReport {
    let entries = raw_faces
        .into_iter()
        .map(|entry| HistoryEntry {
            kind: map_history_kind(entry.kind),
            source_face_index: entry.source_face_index,
            target_face_indices: entry.target_face_indices,
        })
        .collect();
    let edge_entries = raw_edges
        .into_iter()
        .map(|entry| EdgeHistoryEntry {
            kind: map_history_kind(entry.kind),
            source_edge_index: entry.source_edge_index,
            target_edge_indices: entry.target_edge_indices,
            generated_face_indices: entry.generated_face_indices,
        })
        .collect();
    HistoryReport {
        entries,
        edge_entries,
    }
}

fn map_history_kind(kind: ffi::ShimHistoryKind) -> HistoryKind {
    match kind {
        ffi::ShimHistoryKind::Modified => HistoryKind::Modified,
        ffi::ShimHistoryKind::Generated => HistoryKind::Generated,
        ffi::ShimHistoryKind::Deleted => HistoryKind::Deleted,
        _ => HistoryKind::Modified,
    }
}

fn map_surface_kind(kind: ffi::ShimSurfaceKind) -> SurfaceKind {
    match kind {
        ffi::ShimSurfaceKind::Plane => SurfaceKind::Plane,
        ffi::ShimSurfaceKind::Cylinder => SurfaceKind::Cylinder,
        ffi::ShimSurfaceKind::Cone => SurfaceKind::Cone,
        ffi::ShimSurfaceKind::Sphere => SurfaceKind::Sphere,
        ffi::ShimSurfaceKind::Torus => SurfaceKind::Torus,
        ffi::ShimSurfaceKind::BSpline => SurfaceKind::BSpline,
        _ => SurfaceKind::Other,
    }
}

fn map_curve_kind(kind: ffi::ShimCurveKind) -> CurveKind {
    match kind {
        ffi::ShimCurveKind::Line => CurveKind::Line,
        ffi::ShimCurveKind::Circle => CurveKind::Circle,
        ffi::ShimCurveKind::Ellipse => CurveKind::Ellipse,
        ffi::ShimCurveKind::BSpline => CurveKind::BSpline,
        _ => CurveKind::Other,
    }
}

fn map_dihedral_kind(kind: ffi::ShimDihedralKind) -> DihedralKind {
    match kind {
        ffi::ShimDihedralKind::Convex => DihedralKind::Convex,
        ffi::ShimDihedralKind::Concave => DihedralKind::Concave,
        ffi::ShimDihedralKind::Smooth => DihedralKind::Smooth,
        ffi::ShimDihedralKind::Boundary => DihedralKind::Boundary,
        _ => DihedralKind::Boundary,
    }
}

fn to_shim_topo_kind(kind: TopoKind) -> ffi::ShimTopoKind {
    match kind {
        TopoKind::Face => ffi::ShimTopoKind::Face,
        TopoKind::Edge => ffi::ShimTopoKind::Edge,
        TopoKind::Vertex => ffi::ShimTopoKind::Vertex,
    }
}

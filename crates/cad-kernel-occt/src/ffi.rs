#[cxx::bridge(namespace = "cad::occt_shim")]
mod bridge {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[repr(u8)]
    enum ShimErrorCode {
        Ok = 0,
        InvalidInput = 1,
        OcctFailure = 2,
        StdException = 3,
        UnknownCppException = 4,
        IoError = 5,
        EmptyShape = 6,
    }

    #[derive(Debug, Clone)]
    struct ShimStatus {
        code: ShimErrorCode,
        message: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimHistoryKind {
        Modified,
        Generated,
        Deleted,
    }

    #[derive(Debug, Clone)]
    struct ShimHistoryEntry {
        kind: ShimHistoryKind,
        source_face_index: u32,
        target_face_indices: Vec<u32>,
    }

    #[derive(Debug, Clone)]
    struct ShimEdgeHistoryEntry {
        kind: ShimHistoryKind,
        source_edge_index: u32,
        target_edge_indices: Vec<u32>,
        generated_face_indices: Vec<u32>,
    }

    #[derive(Debug, Clone)]
    struct ShimFaceRange {
        face_index: u32,
        start_tri: u32,
        tri_count: u32,
    }

    #[derive(Debug, Clone)]
    struct ShimEdgePolyline {
        edge_index: u32,
        points: Vec<f32>,
    }

    #[derive(Debug, Clone, Default)]
    struct ShimMeshData {
        positions: Vec<f32>,
        normals: Vec<f32>,
        indices: Vec<u32>,
        face_ranges: Vec<ShimFaceRange>,
        edge_polylines: Vec<ShimEdgePolyline>,
    }

    #[derive(Debug, Clone, Copy, Default)]
    struct ShimPlane3D {
        origin: [f64; 3],
        x_axis: [f64; 3],
        y_axis: [f64; 3],
        normal: [f64; 3],
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimProfileCurveKind {
        Line,
        Circle,
        Arc,
    }

    #[derive(Debug, Clone, Copy)]
    struct ShimProfileCurve2D {
        kind: ShimProfileCurveKind,
        p0: [f64; 2],
        p1: [f64; 2],
        center: [f64; 2],
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        ccw: bool,
        entity_id: u32,
        seg_idx: u32,
    }

    #[derive(Debug, Clone, Default)]
    struct ShimProfileLoop2D {
        curves: Vec<ShimProfileCurve2D>,
    }

    #[derive(Debug, Clone, Default)]
    struct ShimProfile2D {
        outer: ShimProfileLoop2D,
        holes: Vec<ShimProfileLoop2D>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimFaceOriginKind {
        TopCap,
        BottomCap,
        Side,
        RevolveStartCap,
        RevolveEndCap,
        RevolveSide,
    }

    #[derive(Debug, Clone, Copy)]
    struct ShimOriginFaceEntry {
        face_index: u32,
        kind: ShimFaceOriginKind,
        entity_id: u32,
        seg_idx: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimBooleanOp {
        Fuse,
        Cut,
        Common,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimSurfaceKind {
        Plane,
        Cylinder,
        Cone,
        Sphere,
        Torus,
        BSpline,
        Other,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimCurveKind {
        Line,
        Circle,
        Ellipse,
        BSpline,
        Other,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimDihedralKind {
        Convex,
        Concave,
        Smooth,
        Boundary,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ShimTopoKind {
        Face,
        Edge,
        Vertex,
    }

    #[derive(Debug, Clone)]
    struct ShimFaceGeomInfo {
        face_index: u32,
        surface_kind: ShimSurfaceKind,
        normal_or_axis: [f64; 3],
        has_normal_or_axis: bool,
        centroid: [f64; 3],
        area: f64,
        has_radius: bool,
        radius: f64,
        bbox_min: [f64; 3],
        bbox_max: [f64; 3],
    }

    #[derive(Debug, Clone)]
    struct ShimEdgeGeomInfo {
        edge_index: u32,
        curve_kind: ShimCurveKind,
        direction_or_axis: [f64; 3],
        has_direction: bool,
        midpoint: [f64; 3],
        length: f64,
        has_radius: bool,
        radius: f64,
        bbox_min: [f64; 3],
        bbox_max: [f64; 3],
        dihedral: ShimDihedralKind,
        adjacent_faces: Vec<u32>,
    }

    #[derive(Debug, Clone, Default)]
    struct ShimShapeTopologyInfo {
        faces: Vec<ShimFaceGeomInfo>,
        edges: Vec<ShimEdgeGeomInfo>,
    }

    #[derive(Debug, Clone, Copy, Default)]
    struct ShimMassProperties {
        volume_mm3: f64,
        surface_area_mm2: f64,
        centroid: [f64; 3],
        bbox_min: [f64; 3],
        bbox_max: [f64; 3],
    }

    #[derive(Debug, Clone, Copy, Default)]
    struct ShimDistanceResult {
        distance_mm: f64,
        point_a: [f64; 3],
        point_b: [f64; 3],
    }

    unsafe extern "C++" {
        include!("shim_common.hpp");
        include!("shim_brep.hpp");
        include!("shim_ops.hpp");
        include!("shim_topology.hpp");

        type ShimErrorCode;
        type OcctShapeWrap;

        fn make_box(dx: f64, dy: f64, dz: f64, status: &mut ShimStatus)
            -> UniquePtr<OcctShapeWrap>;

        fn fillet_all_edges(
            input: &OcctShapeWrap,
            radius: f64,
            out_history: &mut Vec<ShimHistoryEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn tessellate(
            input: &OcctShapeWrap,
            linear_deflection: f64,
            angular_deflection_rad: f64,
            out_mesh: &mut ShimMeshData,
            status: &mut ShimStatus,
        );

        fn export_step(input: &OcctShapeWrap, path: &str, status: &mut ShimStatus);

        fn import_step(path: &str, status: &mut ShimStatus) -> UniquePtr<OcctShapeWrap>;

        fn shape_volume(input: &OcctShapeWrap, status: &mut ShimStatus) -> f64;

        fn shape_face_count(input: &OcctShapeWrap) -> usize;

        fn shape_edge_count(input: &OcctShapeWrap) -> usize;

        fn extrude_profile(
            plane: &ShimPlane3D,
            profile: &ShimProfile2D,
            depth: f64,
            symmetric: bool,
            flip_direction: bool,
            out_origins: &mut Vec<ShimOriginFaceEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn revolve_profile(
            plane: &ShimPlane3D,
            profile: &ShimProfile2D,
            axis_origin: [f64; 3],
            axis_dir: [f64; 3],
            angle_rad: f64,
            out_origins: &mut Vec<ShimOriginFaceEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn boolean_op(
            base: &OcctShapeWrap,
            tool: &OcctShapeWrap,
            op: ShimBooleanOp,
            out_base_history: &mut Vec<ShimHistoryEntry>,
            out_tool_history: &mut Vec<ShimHistoryEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn fillet_edges(
            input: &OcctShapeWrap,
            edge_indices: &[u32],
            radius: f64,
            out_face_history: &mut Vec<ShimHistoryEntry>,
            out_edge_history: &mut Vec<ShimEdgeHistoryEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn chamfer_edges(
            input: &OcctShapeWrap,
            edge_indices: &[u32],
            dist1: f64,
            dist2: f64,
            out_face_history: &mut Vec<ShimHistoryEntry>,
            out_edge_history: &mut Vec<ShimEdgeHistoryEntry>,
            status: &mut ShimStatus,
        ) -> UniquePtr<OcctShapeWrap>;

        fn inspect_topology(
            input: &OcctShapeWrap,
            out_info: &mut ShimShapeTopologyInfo,
            status: &mut ShimStatus,
        );

        fn mass_properties(
            input: &OcctShapeWrap,
            out_props: &mut ShimMassProperties,
            status: &mut ShimStatus,
        );

        fn measure_distance(
            input: &OcctShapeWrap,
            kind_a: ShimTopoKind,
            idx_a: u32,
            kind_b: ShimTopoKind,
            idx_b: u32,
            out_result: &mut ShimDistanceResult,
            status: &mut ShimStatus,
        );
    }
}

pub use bridge::*;

impl ShimStatus {
    pub fn ok() -> Self {
        Self {
            code: ShimErrorCode::Ok,
            message: String::new(),
        }
    }
}

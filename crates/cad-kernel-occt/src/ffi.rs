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

    unsafe extern "C++" {
        include!("shim_common.hpp");
        include!("shim_brep.hpp");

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

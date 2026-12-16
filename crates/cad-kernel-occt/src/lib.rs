use std::fmt;
use std::path::Path;

use cad_types::{
    EdgePolyline, FaceMeshRange, HistoryEntry, HistoryKind, HistoryReport, KernelError,
    KernelErrorCode, TessellatedMesh,
};
use cxx::UniquePtr;

pub mod ffi;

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

    /// Applies a constant-radius fillet to all non-degenerated edges of the shape and returns
    /// the resulting shape paired with its face-evolution `HistoryReport`.
    pub fn fillet_all_edges(&self, radius: f64) -> Result<(Self, HistoryReport), KernelError> {
        let mut status = ffi::ShimStatus::ok();
        let mut raw_history = Vec::new();
        let ptr = ffi::fillet_all_edges(self.inner_ref()?, radius, &mut raw_history, &mut status);
        check_status(&status)?;
        let shape = wrap_ptr(ptr, "fillet_all_edges returned a null shape")?;
        let entries = raw_history
            .into_iter()
            .map(|entry| HistoryEntry {
                kind: map_history_kind(entry.kind),
                source_face_index: entry.source_face_index,
                target_face_indices: entry.target_face_indices,
            })
            .collect();
        Ok((
            shape,
            HistoryReport {
                entries,
                edge_entries: Vec::new(),
            },
        ))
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

fn map_history_kind(kind: ffi::ShimHistoryKind) -> HistoryKind {
    match kind {
        ffi::ShimHistoryKind::Modified => HistoryKind::Modified,
        ffi::ShimHistoryKind::Generated => HistoryKind::Generated,
        ffi::ShimHistoryKind::Deleted => HistoryKind::Deleted,
        _ => HistoryKind::Modified,
    }
}

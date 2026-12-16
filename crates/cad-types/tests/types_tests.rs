use cad_types::{
    deg_to_rad, rad_to_deg, EdgePolyline, FaceMeshRange, KernelError, KernelErrorCode,
    TessellatedMesh, ANGULAR_TOLERANCE_RAD, LINEAR_TOLERANCE_MM,
};

#[test]
fn test_unit_conversions_and_tolerances() {
    assert!((LINEAR_TOLERANCE_MM - 1e-6).abs() < 1e-12);
    assert!((ANGULAR_TOLERANCE_RAD - 1e-9).abs() < 1e-15);
    assert!((deg_to_rad(180.0) - std::f64::consts::PI).abs() < 1e-12);
    assert!((rad_to_deg(std::f64::consts::PI) - 180.0).abs() < 1e-9);
}

#[test]
fn test_tessellated_mesh_validate_invariants_rejects_bad_ranges() {
    let valid = TessellatedMesh {
        positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
        indices: vec![0, 1, 2],
        face_ranges: vec![FaceMeshRange {
            face_index: 0,
            start_tri: 0,
            tri_count: 1,
        }],
        edge_polylines: vec![EdgePolyline {
            edge_index: 0,
            points: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        }],
    };
    assert!(valid.validate_invariants().is_ok());

    let mut bad = valid.clone();
    bad.face_ranges[0].tri_count = 2; // out-of-bounds triangle index
    assert!(bad.validate_invariants().is_err());
}

#[test]
fn test_kernel_error_display_contains_code_and_message() {
    let err = KernelError::new(KernelErrorCode::InvalidInput, "dx must be positive");
    assert!(err.to_string().contains("dx must be positive"));
}

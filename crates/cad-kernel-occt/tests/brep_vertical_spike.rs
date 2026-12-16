use cad_kernel_occt::OcctShape;
use cad_types::{HistoryKind, KernelErrorCode};

#[test]
fn test_box_volume_and_topology_counts() {
    let shape = OcctShape::make_box(10.0, 20.0, 30.0).expect("box should succeed");
    assert_eq!(shape.face_count(), 6);
    assert_eq!(shape.edge_count(), 12);
    let vol = shape.volume().expect("volume should succeed");
    assert!((vol - 6000.0).abs() < 1e-3);
}

#[test]
fn test_fillet_box_history_and_mesh_invariants() {
    let box_shape = OcctShape::make_box(10.0, 20.0, 30.0).unwrap();
    let (filleted, history) = box_shape
        .fillet_all_edges(2.0)
        .expect("fillet should succeed");
    assert_eq!(filleted.face_count(), 26); // 6 box faces + 12 edge fillets + 8 corner blends

    let modified_count = history
        .entries
        .iter()
        .filter(|e| e.kind == HistoryKind::Modified)
        .count();
    let generated_count = history
        .entries
        .iter()
        .filter(|e| e.kind == HistoryKind::Generated)
        .count();
    assert_eq!(modified_count, 6);
    assert!(generated_count >= 12);
    for entry in &history.entries {
        assert!((entry.source_face_index as usize) < 6);
        for &target in &entry.target_face_indices {
            assert!((target as usize) < 26);
        }
    }

    let mesh = filleted
        .tessellate(0.05, 0.25)
        .expect("tessellate should succeed");
    assert!(mesh.validate_invariants().is_ok());
    assert_eq!(mesh.face_ranges.len(), 26);
    assert!(!mesh.edge_polylines.is_empty());

    let total_tris_from_ranges: u32 = mesh.face_ranges.iter().map(|r| r.tri_count).sum();
    assert_eq!(total_tris_from_ranges as usize, mesh.indices.len() / 3);
    for (idx, range) in mesh.face_ranges.iter().enumerate() {
        assert_eq!(range.face_index as usize, idx);
        assert!(range.tri_count > 0, "face {idx} had zero triangles");
    }

    let (normal_chunks, normal_rem) = mesh.normals.as_chunks::<3>();
    assert!(normal_rem.is_empty());
    for chunk in normal_chunks {
        let len = (chunk[0] * chunk[0] + chunk[1] * chunk[1] + chunk[2] * chunk[2]).sqrt();
        assert!(
            (len - 1.0).abs() < 1e-3 && len.is_finite(),
            "non-unit normal: {chunk:?}"
        );
    }

    assert_eq!(mesh.edge_polylines.len(), 48);
    assert!(mesh.edge_polylines.len() <= filleted.edge_count());
    for poly in &mesh.edge_polylines {
        assert!(poly.points.len() >= 6, "edge {} too short", poly.edge_index);
    }

    let mut covered_targets = std::collections::BTreeSet::new();
    for entry in &history.entries {
        for &target in &entry.target_face_indices {
            covered_targets.insert(target);
        }
    }
    assert_eq!(covered_targets.len(), 26);
}

#[test]
fn test_step_export_and_reimport_roundtrip() {
    let (filleted, _) = OcctShape::make_box(10.0, 20.0, 30.0)
        .unwrap()
        .fillet_all_edges(1.5)
        .unwrap();
    let tmp = std::env::temp_dir().join("cad_engine_m0_spike.step");
    filleted
        .export_step(&tmp)
        .expect("export step should succeed");
    let text = std::fs::read_to_string(&tmp).unwrap();
    assert!(text.contains("ISO-10303-21"));
    assert!(text.contains("SI_UNIT(.MILLI.,.METRE.)"));

    let reimported = OcctShape::import_step(&tmp).expect("import step should succeed");
    assert_eq!(reimported.face_count(), 26);
    assert!((reimported.volume().unwrap() - filleted.volume().unwrap()).abs() < 1e-2);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_invalid_geometry_returns_err_never_aborts() {
    let err_box = OcctShape::make_box(-5.0, 20.0, 30.0);
    assert!(err_box.is_err());
    assert_eq!(err_box.err().unwrap().code, KernelErrorCode::InvalidInput);

    let err_nan_box = OcctShape::make_box(f64::NAN, 20.0, 30.0);
    assert_eq!(
        err_nan_box.err().unwrap().code,
        KernelErrorCode::InvalidInput
    );

    let box_shape = OcctShape::make_box(10.0, 10.0, 10.0).unwrap();
    let err_fillet = box_shape.fillet_all_edges(100.0);
    assert!(err_fillet.is_err());

    let err_boundary_fillet = box_shape.fillet_all_edges(5.0);
    assert!(err_boundary_fillet.is_err());

    let err_neg_fillet = box_shape.fillet_all_edges(-1.0);
    assert_eq!(
        err_neg_fillet.err().unwrap().code,
        KernelErrorCode::InvalidInput
    );

    let err_mesh = box_shape.tessellate(0.0, 0.25);
    assert_eq!(err_mesh.err().unwrap().code, KernelErrorCode::InvalidInput);
}

#[test]
fn test_step_import_missing_file_returns_io_error_and_shape_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<OcctShape>();

    let missing = std::env::temp_dir().join("nonexistent_cad_engine_m0_file.step");
    let _ = std::fs::remove_file(&missing);
    let err = OcctShape::import_step(&missing).expect_err("missing STEP file must error");
    assert_eq!(err.code, KernelErrorCode::IoError);
}

#[test]
fn test_box_mesh_normals_point_outward_and_match_winding() {
    let shape = OcctShape::make_box(10.0, 20.0, 30.0).unwrap();
    let mesh = shape.tessellate(0.5, 0.25).unwrap();
    assert!(mesh.validate_invariants().is_ok());
    assert_eq!(mesh.face_ranges.len(), 6);
    assert_eq!(mesh.edge_polylines.len(), 12);

    let center = [5.0_f32, 10.0, 15.0];
    let (tri_chunks, tri_rem) = mesh.indices.as_chunks::<3>();
    assert!(tri_rem.is_empty());
    for tri in tri_chunks {
        let i0 = tri[0] as usize * 3;
        let i1 = tri[1] as usize * 3;
        let i2 = tri[2] as usize * 3;
        let p0 = &mesh.positions[i0..i0 + 3];
        let p1 = &mesh.positions[i1..i1 + 3];
        let p2 = &mesh.positions[i2..i2 + 3];

        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cross = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let n0 = &mesh.normals[i0..i0 + 3];
        let winding_dot = cross[0] * n0[0] + cross[1] * n0[1] + cross[2] * n0[2];
        assert!(
            winding_dot > 0.0,
            "triangle winding opposes vertex normal: cross={cross:?}, n0={n0:?}"
        );

        let outward = [p0[0] - center[0], p0[1] - center[1], p0[2] - center[2]];
        let outward_dot = outward[0] * n0[0] + outward[1] * n0[1] + outward[2] * n0[2];
        assert!(
            outward_dot > 0.0,
            "vertex normal points inward: p0={p0:?}, n0={n0:?}"
        );
    }
}

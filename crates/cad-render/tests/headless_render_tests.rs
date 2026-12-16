use std::io::Cursor;
use std::sync::Arc;
use std::thread;

use cad_render::{HeadlessRenderer, PlacedLabel, RenderOutput};
use cad_types::{
    EdgePolyline, FaceMeshRange, KernelErrorCode, OverlayLabel3D, RenderRequest, SectionPlane,
    TessellatedMesh, TopoKind, ViewPreset,
};

fn assert_send_sync<T: Send + Sync>() {}

/// Builds a valid watertight cube `[0, size]^3` with 6 distinct faces (2 tris each) and 12 edges.
fn make_cube_mesh(size: f32) -> TessellatedMesh {
    let s = size;
    // 6 faces * 4 vertices each = 24 vertices (unshared normals per face for crisp shading)
    #[rustfmt::skip]
    let face_defs: [([f32; 3], [[f32; 3]; 4]); 6] = [
        // 0: -Z bottom
        ([0.0, 0.0, -1.0], [[0.0, 0.0, 0.0], [0.0, s, 0.0], [s, s, 0.0], [s, 0.0, 0.0]]),
        // 1: +Z top
        ([0.0, 0.0, 1.0], [[0.0, 0.0, s], [s, 0.0, s], [s, s, s], [0.0, s, s]]),
        // 2: -Y front
        ([0.0, -1.0, 0.0], [[0.0, 0.0, 0.0], [s, 0.0, 0.0], [s, 0.0, s], [0.0, 0.0, s]]),
        // 3: +Y back
        ([0.0, 1.0, 0.0], [[s, s, 0.0], [0.0, s, 0.0], [0.0, s, s], [s, s, s]]),
        // 4: -X left
        ([-1.0, 0.0, 0.0], [[0.0, s, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, s], [0.0, s, s]]),
        // 5: +X right
        ([1.0, 0.0, 0.0], [[s, 0.0, 0.0], [s, s, 0.0], [s, s, s], [s, 0.0, s]]),
    ];

    let mut positions = Vec::with_capacity(24 * 3);
    let mut normals = Vec::with_capacity(24 * 3);
    let mut indices = Vec::with_capacity(12 * 3);
    let mut face_ranges = Vec::with_capacity(6);

    for (face_idx, (normal, corners)) in face_defs.iter().enumerate() {
        let base_vert = (face_idx * 4) as u32;
        for corner in corners {
            positions.extend_from_slice(corner);
            normals.extend_from_slice(normal);
        }
        indices.extend_from_slice(&[
            base_vert,
            base_vert + 1,
            base_vert + 2,
            base_vert,
            base_vert + 2,
            base_vert + 3,
        ]);
        face_ranges.push(FaceMeshRange {
            face_index: face_idx as u32,
            start_tri: (face_idx * 2) as u32,
            tri_count: 2,
        });
    }

    let corners = [
        [0.0, 0.0, 0.0],
        [s, 0.0, 0.0],
        [s, s, 0.0],
        [0.0, s, 0.0],
        [0.0, 0.0, s],
        [s, 0.0, s],
        [s, s, s],
        [0.0, s, s],
    ];
    let edge_pairs: [(usize, usize); 12] = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    let edge_polylines = edge_pairs
        .iter()
        .enumerate()
        .map(|(idx, &(a, b))| EdgePolyline {
            edge_index: idx as u32,
            points: vec![
                corners[a][0],
                corners[a][1],
                corners[a][2],
                corners[b][0],
                corners[b][1],
                corners[b][2],
            ],
        })
        .collect();

    let mesh = TessellatedMesh {
        positions,
        normals,
        indices,
        face_ranges,
        edge_polylines,
    };
    mesh.validate_invariants()
        .expect("synthetic cube invariants must hold");
    mesh
}

fn default_request(width: u32, height: u32) -> RenderRequest {
    RenderRequest {
        preset: ViewPreset::Iso,
        camera_eye: None,
        camera_target: None,
        width,
        height,
        overlay_tnp_labels: false,
        section_plane: None,
        highlight_face_indices: Vec::new(),
        highlight_edge_indices: Vec::new(),
    }
}

fn decode_png_rgba(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    assert!(bytes.len() > 8, "PNG payload too short");
    assert_eq!(
        &bytes[..8],
        &[137, 80, 78, 71, 13, 10, 26, 10],
        "PNG signature mismatch"
    );
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("valid PNG frame");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn count_non_background_pixels(rgba: &[u8], bg: [u8; 4]) -> usize {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .filter(|px| {
            let dr = (px[0] as i16 - bg[0] as i16).abs();
            let dg = (px[1] as i16 - bg[1] as i16).abs();
            let db = (px[2] as i16 - bg[2] as i16).abs();
            dr > 4 || dg > 4 || db > 4
        })
        .count()
}

#[test]
fn test_headless_render_iso_produces_valid_non_blank_png() {
    assert_send_sync::<HeadlessRenderer>();

    let renderer = HeadlessRenderer::new().expect("HeadlessRenderer::new() should succeed");
    assert!(
        !renderer.backend_info().trim().is_empty(),
        "backend_info should describe active adapter"
    );

    let mesh = make_cube_mesh(20.0);
    let req = default_request(320, 240);
    let output: RenderOutput = renderer
        .render_mesh(&mesh, &[], &req)
        .expect("iso render should succeed");

    assert_eq!(output.width, 320);
    assert_eq!(output.height, 240);
    assert!(output.visible_labels.is_empty());

    let (w, h, rgba) = decode_png_rgba(&output.png_bytes);
    assert_eq!((w, h), (320, 240));
    assert_eq!(rgba.len(), 320 * 240 * 4);

    let bg = [rgba[0], rgba[1], rgba[2], rgba[3]];
    let non_bg = count_non_background_pixels(&rgba, bg);
    assert!(
        non_bg > 1500,
        "rendered cube should cover substantial pixels, got {non_bg}"
    );
}

#[test]
fn test_software_fallback_renderer_works() {
    let renderer =
        HeadlessRenderer::new_software().expect("software WARP adapter should initialize");
    assert!(
        !renderer.backend_info().trim().is_empty(),
        "software backend_info must be populated"
    );

    let mesh = make_cube_mesh(20.0);
    let base_req = default_request(256, 192);
    let base = renderer
        .render_mesh(&mesh, &[], &base_req)
        .expect("base software render should succeed");

    let mut hl_req = default_request(256, 192);
    hl_req.highlight_face_indices = vec![1, 5];
    hl_req.highlight_edge_indices = vec![5, 6];
    let highlighted = renderer
        .render_mesh(&mesh, &[], &hl_req)
        .expect("highlighted software render should succeed");

    let (w, h, base_rgba) = decode_png_rgba(&base.png_bytes);
    let (hw, hh, hl_rgba) = decode_png_rgba(&highlighted.png_bytes);
    assert_eq!((w, h), (256, 192));
    assert_eq!((hw, hh), (256, 192));

    let bg = [base_rgba[0], base_rgba[1], base_rgba[2], base_rgba[3]];
    assert!(
        count_non_background_pixels(&base_rgba, bg) > 1000,
        "software renderer must produce non-blank geometry"
    );

    let diff_pixels = base_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(hl_rgba.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        diff_pixels > 200,
        "highlighting faces and edges should visibly change rendered pixels (changed={diff_pixels})"
    );
}

#[test]
fn test_section_plane_clips_geometry() {
    let renderer = HeadlessRenderer::new_software().expect("software renderer should initialize");
    let mesh = make_cube_mesh(20.0);

    let unclipped_req = default_request(256, 256);
    let unclipped = renderer
        .render_mesh(&mesh, &[], &unclipped_req)
        .expect("unclipped render should succeed");
    let (_, _, unclipped_rgba) = decode_png_rgba(&unclipped.png_bytes);

    // Keep z <= 10.0 (normal = -Z, origin z = 10.0) so top half of cube is cut away,
    // exposing warm coral interior backfaces (#e07a5f).
    let mut clipped_req = default_request(256, 256);
    clipped_req.section_plane = Some(SectionPlane {
        origin: [10.0, 10.0, 10.0],
        normal: [0.0, 0.0, -1.0],
    });
    let clipped = renderer
        .render_mesh(&mesh, &[], &clipped_req)
        .expect("section-clipped render should succeed");
    let (_, _, clipped_rgba) = decode_png_rgba(&clipped.png_bytes);

    let bg = [
        clipped_rgba[0],
        clipped_rgba[1],
        clipped_rgba[2],
        clipped_rgba[3],
    ];
    let unclipped_fg = count_non_background_pixels(&unclipped_rgba, bg);
    let clipped_fg = count_non_background_pixels(&clipped_rgba, bg);
    assert!(
        clipped_fg > 300 && clipped_fg < unclipped_fg,
        "section cut should leave partial geometry (clipped={clipped_fg}, unclipped={unclipped_fg})"
    );

    // Interior backfaces are tinted warm coral (#e07a5f -> strong red over blue/green).
    let coral_pixels = clipped_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > px[1].saturating_add(25) && px[0] > px[2].saturating_add(35))
        .count();
    assert!(
        coral_pixels > 100,
        "section cut should expose warm coral backface interior pixels, got {coral_pixels}"
    );

    // Plane far beyond cube clips 100% of geometry.
    let mut all_clipped_req = default_request(128, 128);
    all_clipped_req.section_plane = Some(SectionPlane {
        origin: [0.0, 0.0, 100.0],
        normal: [0.0, 0.0, 1.0],
    });
    let all_clipped = renderer
        .render_mesh(&mesh, &[], &all_clipped_req)
        .expect("fully-clipped render should succeed");
    let (_, _, all_clipped_rgba) = decode_png_rgba(&all_clipped.png_bytes);
    let bg_all = [
        all_clipped_rgba[0],
        all_clipped_rgba[1],
        all_clipped_rgba[2],
        all_clipped_rgba[3],
    ];
    assert_eq!(
        count_non_background_pixels(&all_clipped_rgba, bg_all),
        0,
        "section plane excluding entire solid should yield blank background"
    );
}

#[test]
fn test_tnp_overlay_labels_drawn_and_reported() {
    let renderer = HeadlessRenderer::new_software().expect("software renderer should initialize");
    let mesh = make_cube_mesh(20.0);

    let labels = vec![
        OverlayLabel3D {
            text: "F:top".to_string(),
            kind: TopoKind::Face,
            position: [10.0, 10.0, 20.0],
        },
        OverlayLabel3D {
            text: "E:rim_01".to_string(),
            kind: TopoKind::Edge,
            position: [10.0, 10.0, 20.0], // identical 3D point tests 2D de-overlap shift
        },
        OverlayLabel3D {
            text: "V:corner".to_string(),
            kind: TopoKind::Vertex,
            position: [20.0, 0.0, 20.0],
        },
        OverlayLabel3D {
            text: "F:clipped".to_string(),
            kind: TopoKind::Face,
            position: [10.0, 10.0, 25.0], // clipped by z <= 22 section plane
        },
    ];

    let mut req = default_request(400, 300);
    req.overlay_tnp_labels = true;
    req.section_plane = Some(SectionPlane {
        origin: [0.0, 0.0, 22.0],
        normal: [0.0, 0.0, -1.0],
    });

    let no_overlay_req = RenderRequest {
        overlay_tnp_labels: false,
        ..req.clone()
    };
    let without_labels = renderer
        .render_mesh(&mesh, &labels, &no_overlay_req)
        .expect("render without overlay should succeed");
    let with_labels = renderer
        .render_mesh(&mesh, &labels, &req)
        .expect("render with overlay should succeed");

    assert_eq!(with_labels.visible_labels.len(), 3);
    assert!(
        !with_labels
            .visible_labels
            .iter()
            .any(|l| l.text == "F:clipped"),
        "clipped label must be omitted from visible_labels"
    );

    let f_top: &PlacedLabel = with_labels
        .visible_labels
        .iter()
        .find(|l| l.text == "F:top")
        .expect("F:top must be visible");
    let e_rim: &PlacedLabel = with_labels
        .visible_labels
        .iter()
        .find(|l| l.text == "E:rim_01")
        .expect("E:rim_01 must be visible");
    assert_ne!(
        (f_top.screen_x, f_top.screen_y),
        (e_rim.screen_x, e_rim.screen_y),
        "overlapping 2D labels must be shifted apart"
    );
    assert!(
        e_rim.screen_y > f_top.screen_y,
        "colliding second label should shift downward"
    );

    let (_, _, rgba_plain) = decode_png_rgba(&without_labels.png_bytes);
    let (_, _, rgba_overlay) = decode_png_rgba(&with_labels.png_bytes);
    let changed = rgba_plain
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba_overlay.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        changed > 200,
        "overlay badges must visibly draw pixels onto PNG (changed={changed})"
    );

    // Check blue face border pixel (#4ea8de = [78, 168, 222]) appears near F:top badge origin
    let mut found_face_border = false;
    for dy in 0..16u32 {
        for dx in 0..48u32 {
            let x = f_top.screen_x + dx;
            let y = f_top.screen_y + dy;
            if x < 400 && y < 300 {
                let idx = ((y * 400 + x) * 4) as usize;
                let px = &rgba_overlay[idx..idx + 4];
                if px[0] == 0x4e && px[1] == 0xa8 && px[2] == 0xde {
                    found_face_border = true;
                }
            }
        }
    }
    assert!(
        found_face_border,
        "Face badge should render #4ea8de border around ({}, {})",
        f_top.screen_x, f_top.screen_y
    );
}

#[test]
fn test_render_rejects_invalid_inputs() {
    let renderer = HeadlessRenderer::new_software().expect("software renderer should initialize");
    let mesh = make_cube_mesh(10.0);

    let zero_dim_req = default_request(0, 240);
    let err = renderer
        .render_mesh(&mesh, &[], &zero_dim_req)
        .expect_err("zero width must return InvalidInput");
    assert_eq!(err.code, KernelErrorCode::InvalidInput);

    let mut bad_mesh = mesh;
    bad_mesh.indices.push(999);
    let valid_req = default_request(128, 128);
    let err = renderer
        .render_mesh(&bad_mesh, &[], &valid_req)
        .expect_err("invalid mesh invariants must return InvalidInput");
    assert_eq!(err.code, KernelErrorCode::InvalidInput);
}

#[test]
fn test_empty_mesh_and_additional_invalid_inputs() {
    let renderer = HeadlessRenderer::new_software().expect("software renderer should initialize");

    // Empty watertight-invariant mesh renders clean blank background without panicking.
    let empty_mesh = TessellatedMesh::default();
    let req = default_request(128, 96);
    let out = renderer
        .render_mesh(&empty_mesh, &[], &req)
        .expect("empty mesh should render blank background");
    let (w, h, rgba) = decode_png_rgba(&out.png_bytes);
    assert_eq!((w, h), (128, 96));
    let bg = [rgba[0], rgba[1], rgba[2], rgba[3]];
    assert_eq!(count_non_background_pixels(&rgba, bg), 0);

    // Zero height, oversized dimensions, zero section normal, and coinciding camera fail with InvalidInput.
    let cube = make_cube_mesh(10.0);
    for bad_req in [
        default_request(128, 0),
        default_request(4097, 128),
        RenderRequest {
            section_plane: Some(SectionPlane {
                origin: [0.0, 0.0, 0.0],
                normal: [0.0, 0.0, 0.0],
            }),
            ..default_request(128, 128)
        },
        RenderRequest {
            camera_eye: Some([5.0, 5.0, 5.0]),
            camera_target: Some([5.0, 5.0, 5.0]),
            ..default_request(128, 128)
        },
    ] {
        let err = renderer
            .render_mesh(&cube, &[], &bad_req)
            .expect_err("invalid request should be rejected");
        assert_eq!(err.code, KernelErrorCode::InvalidInput);
    }
}

#[test]
fn test_renderer_shared_across_threads_and_all_presets() {
    let renderer =
        Arc::new(HeadlessRenderer::new_software().expect("software renderer should initialize"));
    let mesh = Arc::new(make_cube_mesh(20.0));
    let presets = [
        ViewPreset::Iso,
        ViewPreset::Front,
        ViewPreset::Back,
        ViewPreset::Top,
        ViewPreset::Bottom,
        ViewPreset::Right,
        ViewPreset::Left,
    ];

    let handles: Vec<_> = presets
        .into_iter()
        .map(|preset| {
            let renderer = Arc::clone(&renderer);
            let mesh = Arc::clone(&mesh);
            thread::spawn(move || {
                let mut req = default_request(160, 120);
                req.preset = preset;
                let out = renderer
                    .render_mesh(&mesh, &[], &req)
                    .expect("preset render should succeed");
                let (_, _, rgba) = decode_png_rgba(&out.png_bytes);
                let bg = [rgba[0], rgba[1], rgba[2], rgba[3]];
                assert!(
                    count_non_background_pixels(&rgba, bg) > 400,
                    "preset {preset:?} should render visible cube"
                );
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("render thread should not panic");
    }

    // Explicit camera_eye / camera_target also renders cleanly.
    let mut custom_req = default_request(160, 120);
    custom_req.camera_eye = Some([10.0, 10.0, 60.0]);
    custom_req.camera_target = Some([10.0, 10.0, 10.0]);
    let custom_out = renderer
        .render_mesh(&mesh, &[], &custom_req)
        .expect("custom camera render should succeed");
    let (_, _, custom_rgba) = decode_png_rgba(&custom_out.png_bytes);
    let bg = [
        custom_rgba[0],
        custom_rgba[1],
        custom_rgba[2],
        custom_rgba[3],
    ];
    assert!(count_non_background_pixels(&custom_rgba, bg) > 400);
}

#[test]
fn test_concurrent_renderer_initialization_and_software_fallback() {
    let handles: Vec<_> = (0..6)
        .map(|i| {
            thread::spawn(move || {
                let renderer = if i % 2 == 0 {
                    HeadlessRenderer::new().expect("HeadlessRenderer::new() should be thread-safe")
                } else {
                    HeadlessRenderer::new_software()
                        .expect("HeadlessRenderer::new_software() should be thread-safe")
                };
                let mesh = make_cube_mesh(15.0);
                let out = renderer
                    .render_mesh(&mesh, &[], &default_request(96, 96))
                    .expect("concurrent render after init should succeed");
                let (_, _, rgba) = decode_png_rgba(&out.png_bytes);
                let bg = [rgba[0], rgba[1], rgba[2], rgba[3]];
                assert!(count_non_background_pixels(&rgba, bg) > 200);
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("init thread should not panic");
    }
}

#[test]
fn test_highlight_does_not_bleed_across_shared_vertices() {
    let renderer = HeadlessRenderer::new_software().expect("software renderer should initialize");

    // 8 shared corner vertices shared across +Z top face (face 0) and -Y front face (face 1).
    let s = 20.0;
    let corners = [
        [0.0, 0.0, 0.0],
        [s, 0.0, 0.0],
        [s, s, 0.0],
        [0.0, s, 0.0],
        [0.0, 0.0, s],
        [s, 0.0, s],
        [s, s, s],
        [0.0, s, s],
    ];
    let positions: Vec<f32> = corners.iter().flat_map(|c| c.iter().copied()).collect();
    let normals: Vec<f32> = corners
        .iter()
        .flat_map(|c| {
            let v = glam::Vec3::new(c[0] - 10.0, c[1] - 10.0, c[2] - 10.0).normalize();
            [v.x, v.y, v.z]
        })
        .collect();
    // Face 0 (+Z top): verts 4,5,6,7. Face 1 (-Y front): verts 0,1,5,4 (shares 4 and 5!).
    let indices = vec![
        4, 5, 6, 4, 6, 7, // face 0 (+Z top)
        0, 1, 5, 0, 5, 4, // face 1 (-Y front)
    ];
    let shared_mesh = TessellatedMesh {
        positions,
        normals,
        indices,
        face_ranges: vec![
            FaceMeshRange {
                face_index: 0,
                start_tri: 0,
                tri_count: 2,
            },
            FaceMeshRange {
                face_index: 1,
                start_tri: 2,
                tri_count: 2,
            },
        ],
        edge_polylines: Vec::new(),
    };
    shared_mesh
        .validate_invariants()
        .expect("shared mesh valid");

    // Look squarely at the unhighlighted -Y front face (face 1).
    // If face 0 (+Z top) is highlighted, shared vertices 4 and 5 must NOT bleed blue onto face 1.
    let mut base_req = default_request(160, 160);
    base_req.preset = ViewPreset::Front;
    let base = renderer
        .render_mesh(&shared_mesh, &[], &base_req)
        .expect("front base render");

    let mut hl_req = base_req.clone();
    hl_req.highlight_face_indices = vec![0];
    let with_top_hl = renderer
        .render_mesh(&shared_mesh, &[], &hl_req)
        .expect("front render with top face highlighted");

    let (_, _, base_rgba) = decode_png_rgba(&base.png_bytes);
    let (_, _, hl_rgba) = decode_png_rgba(&with_top_hl.png_bytes);
    assert_eq!(
        base_rgba, hl_rgba,
        "highlighting face 0 must not bleed onto adjacent face 1 via shared vertices"
    );
}

use std::fmt::Write as _;
use std::path::Path;

use cad_types::{DocError, TessellatedMesh};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Supported CAD geometry and mesh export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ExportFormat {
    Step,
    StlBinary,
    StlAscii,
    Glb,
}

/// Exports `mesh` to a binary STL file (`84 + 50 * tri_count` bytes) and returns bytes written.
pub fn export_stl_binary(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError> {
    validate_mesh_for_export(mesh)?;
    ensure_parent_dir(path)?;

    let tri_count = mesh.indices.len() / 3;
    let tri_count_u32 = u32::try_from(tri_count).map_err(|_| {
        DocError::InvalidInput(format!("triangle count {tri_count} exceeds STL u32 limit"))
    })?;
    let total_bytes = 84usize + 50usize * tri_count;
    let mut out = Vec::with_capacity(total_bytes);

    let mut header = [0u8; 80];
    let tag = b"cad-engine binary STL";
    header[..tag.len()].copy_from_slice(tag);
    out.extend_from_slice(&header);
    out.extend_from_slice(&tri_count_u32.to_le_bytes());

    for &[i0, i1, i2] in mesh.indices.as_chunks::<3>().0 {
        let v0 = vertex_at(&mesh.positions, i0);
        let v1 = vertex_at(&mesh.positions, i1);
        let v2 = vertex_at(&mesh.positions, i2);
        let normal = compute_triangle_normal(v0, v1, v2);

        push_vec3_le(&mut out, normal);
        push_vec3_le(&mut out, v0);
        push_vec3_le(&mut out, v1);
        push_vec3_le(&mut out, v2);
        out.extend_from_slice(&0u16.to_le_bytes());
    }

    write_file_bytes(path, &out)
}

/// Exports `mesh` to an ASCII STL file and returns bytes written.
pub fn export_stl_ascii(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError> {
    validate_mesh_for_export(mesh)?;
    ensure_parent_dir(path)?;

    let tri_count = mesh.indices.len() / 3;
    let mut out = String::with_capacity(64 + tri_count * 160);
    out.push_str("solid cad_engine\n");

    for &[i0, i1, i2] in mesh.indices.as_chunks::<3>().0 {
        let v0 = vertex_at(&mesh.positions, i0);
        let v1 = vertex_at(&mesh.positions, i1);
        let v2 = vertex_at(&mesh.positions, i2);
        let n = compute_triangle_normal(v0, v1, v2);

        let _ = writeln!(out, "facet normal {} {} {}", n[0], n[1], n[2]);
        out.push_str("  outer loop\n");
        let _ = writeln!(out, "    vertex {} {} {}", v0[0], v0[1], v0[2]);
        let _ = writeln!(out, "    vertex {} {} {}", v1[0], v1[1], v1[2]);
        let _ = writeln!(out, "    vertex {} {} {}", v2[0], v2[1], v2[2]);
        out.push_str("  endloop\n");
        out.push_str("endfacet\n");
    }

    out.push_str("endsolid cad_engine\n");
    write_file_bytes(path, out.as_bytes())
}

/// Exports `mesh` to a self-contained glTF 2.0 binary (`.glb`) file and returns bytes written.
pub fn export_glb(mesh: &TessellatedMesh, path: &Path) -> Result<u64, DocError> {
    validate_mesh_for_export(mesh)?;
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return Err(DocError::InvalidInput(
            "cannot export an empty mesh to GLB".to_string(),
        ));
    }
    ensure_parent_dir(path)?;

    let vertex_count = mesh.positions.len() / 3;
    let index_count = mesh.indices.len();
    let (pos_min, pos_max) = compute_position_bounds(&mesh.positions);

    let pos_len = mesh.positions.len() * std::mem::size_of::<f32>();
    let norm_offset = pos_len;
    let norm_len = mesh.normals.len() * std::mem::size_of::<f32>();
    let idx_offset = norm_offset + norm_len;
    let idx_len = mesh.indices.len() * std::mem::size_of::<u32>();
    let bin_unpadded_len = idx_offset + idx_len;
    let bin_pad = (4 - (bin_unpadded_len % 4)) % 4;
    let bin_padded_len = bin_unpadded_len + bin_pad;

    let mut bin_chunk = Vec::with_capacity(bin_padded_len);
    for &p in &mesh.positions {
        bin_chunk.extend_from_slice(&p.to_le_bytes());
    }
    for &n in &mesh.normals {
        bin_chunk.extend_from_slice(&n.to_le_bytes());
    }
    for &idx in &mesh.indices {
        bin_chunk.extend_from_slice(&idx.to_le_bytes());
    }
    bin_chunk.resize(bin_padded_len, 0x00);

    let gltf_json = json!({
        "asset": {
            "version": "2.0",
            "generator": "cad-engine"
        },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{
            "primitives": [{
                "attributes": {
                    "POSITION": 0,
                    "NORMAL": 1
                },
                "indices": 2,
                "mode": 4
            }]
        }],
        "buffers": [{
            "byteLength": bin_padded_len
        }],
        "bufferViews": [
            {
                "buffer": 0,
                "byteOffset": 0,
                "byteLength": pos_len,
                "target": 34962
            },
            {
                "buffer": 0,
                "byteOffset": norm_offset,
                "byteLength": norm_len,
                "target": 34962
            },
            {
                "buffer": 0,
                "byteOffset": idx_offset,
                "byteLength": idx_len,
                "target": 34963
            }
        ],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": vertex_count,
                "type": "VEC3",
                "min": [pos_min[0], pos_min[1], pos_min[2]],
                "max": [pos_max[0], pos_max[1], pos_max[2]]
            },
            {
                "bufferView": 1,
                "componentType": 5126,
                "count": vertex_count,
                "type": "VEC3"
            },
            {
                "bufferView": 2,
                "componentType": 5125,
                "count": index_count,
                "type": "SCALAR"
            }
        ]
    });

    let mut json_chunk = serde_json::to_vec(&gltf_json)
        .map_err(|e| DocError::InvalidInput(format!("failed to serialize GLB JSON chunk: {e}")))?;
    let json_pad = (4 - (json_chunk.len() % 4)) % 4;
    json_chunk.resize(json_chunk.len() + json_pad, b' ');

    let total_len = 12usize + 8 + json_chunk.len() + 8 + bin_chunk.len();
    let total_len_u32 = u32::try_from(total_len)
        .map_err(|_| DocError::InvalidInput("GLB output exceeds 4 GiB limit".to_string()))?;
    let json_len_u32 = u32::try_from(json_chunk.len())
        .map_err(|_| DocError::InvalidInput("GLB JSON chunk exceeds 4 GiB limit".to_string()))?;
    let bin_len_u32 = u32::try_from(bin_chunk.len())
        .map_err(|_| DocError::InvalidInput("GLB BIN chunk exceeds 4 GiB limit".to_string()))?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes()); // "glTF"
    out.extend_from_slice(&2u32.to_le_bytes()); // version 2
    out.extend_from_slice(&total_len_u32.to_le_bytes());

    out.extend_from_slice(&json_len_u32.to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // "JSON"
    out.extend_from_slice(&json_chunk);

    out.extend_from_slice(&bin_len_u32.to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes()); // "BIN\0"
    out.extend_from_slice(&bin_chunk);

    write_file_bytes(path, &out)
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<(), DocError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            DocError::IoError(format!(
                "failed to create export directory '{}': {e}",
                parent.display()
            ))
        })?;
    }
    Ok(())
}

fn validate_mesh_for_export(mesh: &TessellatedMesh) -> Result<(), DocError> {
    mesh.validate_invariants().map_err(DocError::InvalidInput)?;
    if mesh.positions.iter().any(|v| !v.is_finite()) {
        return Err(DocError::InvalidInput(
            "mesh positions contain non-finite coordinates".to_string(),
        ));
    }
    if mesh.normals.iter().any(|v| !v.is_finite()) {
        return Err(DocError::InvalidInput(
            "mesh normals contain non-finite coordinates".to_string(),
        ));
    }
    Ok(())
}

#[inline]
fn vertex_at(positions: &[f32], vertex_index: u32) -> [f32; 3] {
    let base = (vertex_index as usize) * 3;
    [positions[base], positions[base + 1], positions[base + 2]]
}

fn compute_triangle_normal(v0: [f32; 3], v1: [f32; 3], v2: [f32; 3]) -> [f32; 3] {
    let ux = f64::from(v1[0]) - f64::from(v0[0]);
    let uy = f64::from(v1[1]) - f64::from(v0[1]);
    let uz = f64::from(v1[2]) - f64::from(v0[2]);

    let wx = f64::from(v2[0]) - f64::from(v0[0]);
    let wy = f64::from(v2[1]) - f64::from(v0[1]);
    let wz = f64::from(v2[2]) - f64::from(v0[2]);

    let nx = uy * wz - uz * wy;
    let ny = uz * wx - ux * wz;
    let nz = ux * wy - uy * wx;

    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if !len.is_finite() || len <= 1e-12 {
        [0.0, 0.0, 0.0]
    } else {
        [(nx / len) as f32, (ny / len) as f32, (nz / len) as f32]
    }
}

fn compute_position_bounds(positions: &[f32]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in positions.as_chunks::<3>().0 {
        for i in 0..3 {
            if p[i] < min[i] {
                min[i] = p[i];
            }
            if p[i] > max[i] {
                max[i] = p[i];
            }
        }
    }
    (min, max)
}

#[inline]
fn push_vec3_le(out: &mut Vec<u8>, v: [f32; 3]) {
    out.extend_from_slice(&v[0].to_le_bytes());
    out.extend_from_slice(&v[1].to_le_bytes());
    out.extend_from_slice(&v[2].to_le_bytes());
}

fn write_file_bytes(path: &Path, bytes: &[u8]) -> Result<u64, DocError> {
    std::fs::write(path, bytes).map_err(|e| {
        DocError::IoError(format!(
            "failed to write export file '{}': {e}",
            path.display()
        ))
    })?;
    Ok(bytes.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn degenerate_triangle_and_empty_mesh_export_edges() {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cad_doc_export_unit_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let empty_mesh = TessellatedMesh::default();
        let empty_stl = dir.join("empty.stl");
        assert_eq!(export_stl_binary(&empty_mesh, &empty_stl).unwrap(), 84);
        assert!(export_glb(&empty_mesh, &dir.join("empty.glb")).is_err());

        let degen = TessellatedMesh {
            positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let degen_stl = dir.join("degen.stl");
        assert_eq!(export_stl_binary(&degen, &degen_stl).unwrap(), 134);
        let bytes = std::fs::read(&degen_stl).unwrap();
        let n0 = f32::from_le_bytes(bytes[84..88].try_into().unwrap());
        let n1 = f32::from_le_bytes(bytes[88..92].try_into().unwrap());
        let n2 = f32::from_le_bytes(bytes[92..96].try_into().unwrap());
        assert_eq!([n0, n1, n2], [0.0, 0.0, 0.0]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

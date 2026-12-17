use cad_doc::{DocSummary, ParamTable, TopoInspectItem, TreeSummaryFeature};
use cad_types::{FeatureId, TessellatedMesh, TopoKind};
use serde::{Deserialize, Serialize};

/// Magic header bytes identifying a `CMESH1` binary viewport mesh frame (`"CMSH"`).
pub const CMESH_MAGIC: [u8; 4] = *b"CMSH";

/// Binary protocol version for `CMESH1` mesh frames.
pub const CMESH_VERSION: u32 = 1;

const HEADER_BYTES: usize = 24;
const COUNTS_BYTES: usize = 20;

/// Client-to-daemon JSON WebSocket commands sent over `/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsClientMessage {
    ListDocs,
    Subscribe {
        doc_id: String,
    },
    Unsubscribe,
    Pick {
        doc_id: String,
        #[serde(default)]
        body: Option<String>,
        kind: TopoKind,
        index: u32,
        #[serde(default)]
        append: bool,
        #[serde(default)]
        hover: bool,
    },
    ClearSelection {
        doc_id: String,
    },
    SetParam {
        doc_id: String,
        name: String,
        expression: String,
    },
    SetRollback {
        doc_id: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    SuppressFeature {
        doc_id: String,
        feature_id: String,
        suppressed: bool,
    },
    Undo {
        doc_id: String,
    },
    Redo {
        doc_id: String,
    },
}

/// Daemon-to-client JSON WebSocket messages pushed over `/ws`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum WsServerMessage {
    DocsList {
        docs: Vec<DocSummary>,
    },
    DocState {
        doc_id: String,
        doc_name: String,
        version: u64,
        rollback_cursor: Option<FeatureId>,
        params: ParamTable,
        features: Vec<TreeSummaryFeature>,
        bodies: Vec<String>,
        removed_bodies: Vec<String>,
    },
    SelectionState {
        doc_id: String,
        items: Vec<TopoInspectItem>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bodies: Vec<String>,
    },
    HoverInfo {
        doc_id: String,
        body: String,
        item: Option<TopoInspectItem>,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Decoded contents of a `CMESH1` little-endian binary WebSocket frame.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedMeshFrame {
    pub doc_id: String,
    pub body_name: String,
    pub doc_version: u64,
    pub vertex_count: u32,
    pub index_count: u32,
    pub face_range_count: u32,
    pub edge_count: u32,
    pub edge_vertex_count: u32,
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub face_ids: Vec<u32>,
    pub indices: Vec<u32>,
    pub edge_positions: Vec<f32>,
    pub edge_ids: Vec<u32>,
}

struct ExpandedMeshBuffers {
    positions: Vec<f32>,
    normals: Vec<f32>,
    face_ids: Vec<u32>,
    indices: Vec<u32>,
    edge_positions: Vec<f32>,
    edge_ids: Vec<u32>,
}

/// Encodes a [`TessellatedMesh`] into a 4-byte-aligned little-endian `CMESH1` binary frame.
pub fn encode_mesh_frame(
    doc_id: &str,
    body_name: &str,
    doc_version: u64,
    mesh: &TessellatedMesh,
) -> Result<Vec<u8>, String> {
    mesh.validate_invariants()?;

    let doc_id_bytes = doc_id.as_bytes();
    let body_name_bytes = body_name.as_bytes();
    let doc_id_len = u32::try_from(doc_id_bytes.len())
        .map_err(|_| "doc_id length exceeds u32::MAX".to_string())?;
    let body_name_len = u32::try_from(body_name_bytes.len())
        .map_err(|_| "body_name length exceeds u32::MAX".to_string())?;

    let expanded = expand_mesh_buffers(mesh)?;

    let vertex_count = u32::try_from(expanded.face_ids.len())
        .map_err(|_| "expanded vertex count exceeds u32::MAX".to_string())?;
    let index_count = u32::try_from(expanded.indices.len())
        .map_err(|_| "expanded index count exceeds u32::MAX".to_string())?;
    let face_range_count = u32::try_from(mesh.face_ranges.len())
        .map_err(|_| "face_range_count exceeds u32::MAX".to_string())?;
    let edge_count = u32::try_from(mesh.edge_polylines.len())
        .map_err(|_| "edge_count exceeds u32::MAX".to_string())?;
    let edge_vertex_count = u32::try_from(expanded.edge_ids.len())
        .map_err(|_| "edge_vertex_count exceeds u32::MAX".to_string())?;

    let raw_header_end = HEADER_BYTES
        .checked_add(doc_id_bytes.len())
        .and_then(|n| n.checked_add(body_name_bytes.len()))
        .ok_or_else(|| "header byte size overflow".to_string())?;
    let aligned_header_end = (raw_header_end + 3) & !3;
    let pad_bytes = aligned_header_end - raw_header_end;

    let payload_words = expanded
        .positions
        .len()
        .checked_add(expanded.normals.len())
        .and_then(|n| n.checked_add(expanded.face_ids.len()))
        .and_then(|n| n.checked_add(expanded.indices.len()))
        .and_then(|n| n.checked_add(expanded.edge_positions.len()))
        .and_then(|n| n.checked_add(expanded.edge_ids.len()))
        .ok_or_else(|| "mesh frame word count overflow".to_string())?;
    let total_bytes = aligned_header_end
        .checked_add(COUNTS_BYTES)
        .and_then(|n| n.checked_add(payload_words.checked_mul(4)?))
        .ok_or_else(|| "mesh frame byte size overflow".to_string())?;

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&CMESH_MAGIC);
    out.extend_from_slice(&CMESH_VERSION.to_le_bytes());
    out.extend_from_slice(&doc_version.to_le_bytes());
    out.extend_from_slice(&doc_id_len.to_le_bytes());
    out.extend_from_slice(&body_name_len.to_le_bytes());
    out.extend_from_slice(doc_id_bytes);
    out.extend_from_slice(body_name_bytes);
    out.resize(out.len() + pad_bytes, 0u8);

    out.extend_from_slice(&vertex_count.to_le_bytes());
    out.extend_from_slice(&index_count.to_le_bytes());
    out.extend_from_slice(&face_range_count.to_le_bytes());
    out.extend_from_slice(&edge_count.to_le_bytes());
    out.extend_from_slice(&edge_vertex_count.to_le_bytes());

    write_f32_le(&mut out, &expanded.positions);
    write_f32_le(&mut out, &expanded.normals);
    write_u32_le(&mut out, &expanded.face_ids);
    write_u32_le(&mut out, &expanded.indices);
    write_f32_le(&mut out, &expanded.edge_positions);
    write_u32_le(&mut out, &expanded.edge_ids);

    Ok(out)
}

/// Decodes and validates a `CMESH1` little-endian binary frame.
pub fn decode_mesh_frame(bytes: &[u8]) -> Result<DecodedMeshFrame, String> {
    if bytes.len() < HEADER_BYTES + COUNTS_BYTES {
        return Err(format!(
            "CMESH1 frame too short ({} bytes, need at least {})",
            bytes.len(),
            HEADER_BYTES + COUNTS_BYTES
        ));
    }
    if bytes[0..4] != CMESH_MAGIC {
        return Err("invalid CMESH1 magic header".to_string());
    }

    let version = read_u32_at(bytes, 4)?;
    if version != CMESH_VERSION {
        return Err(format!("unsupported CMESH1 version {version}"));
    }

    let doc_version = read_u64_at(bytes, 8)?;
    let doc_id_len = read_u32_at(bytes, 16)? as usize;
    let body_name_len = read_u32_at(bytes, 20)? as usize;

    let doc_id_end = HEADER_BYTES
        .checked_add(doc_id_len)
        .ok_or_else(|| "doc_id length overflow".to_string())?;
    let body_name_end = doc_id_end
        .checked_add(body_name_len)
        .ok_or_else(|| "body_name length overflow".to_string())?;
    let aligned_header_end = body_name_end
        .checked_add(3)
        .map(|n| n & !3)
        .ok_or_else(|| "aligned header offset overflow".to_string())?;
    let counts_end = aligned_header_end
        .checked_add(COUNTS_BYTES)
        .ok_or_else(|| "counts end offset overflow".to_string())?;

    if bytes.len() < counts_end {
        return Err(format!(
            "truncated CMESH1 header/counts: have {} bytes, need {counts_end}",
            bytes.len()
        ));
    }

    let doc_id = std::str::from_utf8(&bytes[HEADER_BYTES..doc_id_end])
        .map_err(|e| format!("invalid UTF-8 in doc_id: {e}"))?
        .to_string();
    let body_name = std::str::from_utf8(&bytes[doc_id_end..body_name_end])
        .map_err(|e| format!("invalid UTF-8 in body_name: {e}"))?
        .to_string();

    let vertex_count = read_u32_at(bytes, aligned_header_end)?;
    let index_count = read_u32_at(bytes, aligned_header_end + 4)?;
    let face_range_count = read_u32_at(bytes, aligned_header_end + 8)?;
    let edge_count = read_u32_at(bytes, aligned_header_end + 12)?;
    let edge_vertex_count = read_u32_at(bytes, aligned_header_end + 16)?;

    let pos_len = (vertex_count as usize)
        .checked_mul(3)
        .ok_or_else(|| "vertex position count overflow".to_string())?;
    let norm_len = pos_len;
    let face_id_len = vertex_count as usize;
    let idx_len = index_count as usize;
    let edge_pos_len = (edge_vertex_count as usize)
        .checked_mul(3)
        .ok_or_else(|| "edge position count overflow".to_string())?;
    let edge_id_len = edge_vertex_count as usize;

    let total_words = pos_len
        .checked_add(norm_len)
        .and_then(|n| n.checked_add(face_id_len))
        .and_then(|n| n.checked_add(idx_len))
        .and_then(|n| n.checked_add(edge_pos_len))
        .and_then(|n| n.checked_add(edge_id_len))
        .ok_or_else(|| "CMESH1 payload word count overflow".to_string())?;
    let expected_len = counts_end
        .checked_add(
            total_words
                .checked_mul(4)
                .ok_or_else(|| "CMESH1 payload byte size overflow".to_string())?,
        )
        .ok_or_else(|| "CMESH1 frame total byte size overflow".to_string())?;

    if bytes.len() != expected_len {
        return Err(format!(
            "CMESH1 frame length mismatch: got {} bytes, expected {expected_len}",
            bytes.len()
        ));
    }

    let mut cursor = &bytes[counts_end..];
    let positions = read_f32_le(&mut cursor, pos_len)?;
    let normals = read_f32_le(&mut cursor, norm_len)?;
    let face_ids = read_u32_le(&mut cursor, face_id_len)?;
    let indices = read_u32_le(&mut cursor, idx_len)?;
    let edge_positions = read_f32_le(&mut cursor, edge_pos_len)?;
    let edge_ids = read_u32_le(&mut cursor, edge_id_len)?;

    Ok(DecodedMeshFrame {
        doc_id,
        body_name,
        doc_version,
        vertex_count,
        index_count,
        face_range_count,
        edge_count,
        edge_vertex_count,
        positions,
        normals,
        face_ids,
        indices,
        edge_positions,
        edge_ids,
    })
}

fn expand_mesh_buffers(mesh: &TessellatedMesh) -> Result<ExpandedMeshBuffers, String> {
    let expanded_tri_count: usize = if !mesh.face_ranges.is_empty() {
        mesh.face_ranges
            .iter()
            .try_fold(0usize, |acc, r| acc.checked_add(r.tri_count as usize))
            .ok_or_else(|| "expanded triangle count overflow".to_string())?
    } else {
        mesh.indices.len() / 3
    };
    let expanded_vert_count = expanded_tri_count
        .checked_mul(3)
        .ok_or_else(|| "expanded vertex count overflow".to_string())?;

    let mut positions = Vec::with_capacity(expanded_vert_count * 3);
    let mut normals = Vec::with_capacity(expanded_vert_count * 3);
    let mut face_ids = Vec::with_capacity(expanded_vert_count);
    let mut indices = Vec::with_capacity(expanded_vert_count);

    let mut next_seq_idx: u32 = 0;
    let mut push_tri = |tri: &[u32], face_index: u32| -> Result<(), String> {
        for &raw_idx in tri {
            let v = raw_idx as usize;
            let base = v * 3;
            positions.extend_from_slice(&mesh.positions[base..base + 3]);
            normals.extend_from_slice(&mesh.normals[base..base + 3]);
            face_ids.push(face_index);
            indices.push(next_seq_idx);
            next_seq_idx = next_seq_idx
                .checked_add(1)
                .ok_or_else(|| "sequential vertex index overflow".to_string())?;
        }
        Ok(())
    };

    if !mesh.face_ranges.is_empty() {
        for range in &mesh.face_ranges {
            let start = range.start_tri as usize;
            let end = start + range.tri_count as usize;
            for tri_idx in start..end {
                let base = tri_idx * 3;
                push_tri(&mesh.indices[base..base + 3], range.face_index)?;
            }
        }
    } else if !mesh.indices.is_empty() {
        for tri in mesh.indices.as_chunks::<3>().0 {
            push_tri(tri, 0)?;
        }
    }

    let edge_seg_count: usize = mesh
        .edge_polylines
        .iter()
        .map(|p| (p.points.len() / 3).saturating_sub(1))
        .sum();
    let edge_vert_count = edge_seg_count
        .checked_mul(2)
        .ok_or_else(|| "edge vertex count overflow".to_string())?;
    let mut edge_positions = Vec::with_capacity(edge_vert_count * 3);
    let mut edge_ids = Vec::with_capacity(edge_vert_count);

    for poly in &mesh.edge_polylines {
        for seg in poly.points.as_chunks::<3>().0.windows(2) {
            edge_positions.extend_from_slice(&seg[0]);
            edge_positions.extend_from_slice(&seg[1]);
            edge_ids.push(poly.edge_index);
            edge_ids.push(poly.edge_index);
        }
    }

    Ok(ExpandedMeshBuffers {
        positions,
        normals,
        face_ids,
        indices,
        edge_positions,
        edge_ids,
    })
}

fn write_f32_le(out: &mut Vec<u8>, values: &[f32]) {
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn write_u32_le(out: &mut Vec<u8>, values: &[u32]) {
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn read_u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("missing u32 at offset {offset}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_at(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| format!("missing u64 at offset {offset}"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_le_words<T>(
    cursor: &mut &[u8],
    count: usize,
    decode: fn([u8; 4]) -> T,
) -> Result<Vec<T>, String> {
    let byte_len = count
        .checked_mul(4)
        .ok_or_else(|| "array byte length overflow".to_string())?;
    if cursor.len() < byte_len {
        return Err("unexpected EOF reading CMESH1 array".to_string());
    }
    let (chunk, rest) = cursor.split_at(byte_len);
    *cursor = rest;
    let mut out = Vec::with_capacity(count);
    for &b in chunk.as_chunks::<4>().0 {
        out.push(decode(b));
    }
    Ok(out)
}

fn read_f32_le(cursor: &mut &[u8], count: usize) -> Result<Vec<f32>, String> {
    read_le_words(cursor, count, f32::from_le_bytes)
}

fn read_u32_le(cursor: &mut &[u8], count: usize) -> Result<Vec<u32>, String> {
    read_le_words(cursor, count, u32::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use cad_types::{EdgePolyline, FaceMeshRange, TessellatedMesh};

    use super::*;

    #[test]
    fn padding_covers_all_mod4_remainders_and_rejects_bad_frames() {
        let mesh = TessellatedMesh {
            positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
            indices: vec![0, 1, 2],
            face_ranges: vec![FaceMeshRange {
                face_index: 5,
                start_tri: 0,
                tri_count: 1,
            }],
            edge_polylines: vec![EdgePolyline {
                edge_index: 3,
                points: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            }],
        };

        for (doc_id, body_name, expected_pad) in [
            ("ab", "cd", 0usize),    // 24 + 4 = 28 -> 0 pad
            ("abc", "de", 3usize),   // 24 + 5 = 29 -> 3 pad
            ("abcd", "ef", 2usize),  // 24 + 6 = 30 -> 2 pad
            ("abcde", "fg", 1usize), // 24 + 7 = 31 -> 1 pad
        ] {
            let frame = encode_mesh_frame(doc_id, body_name, 7, &mesh).unwrap();
            let raw_end = 24 + doc_id.len() + body_name.len();
            assert_eq!(
                &frame[raw_end..raw_end + expected_pad],
                &vec![0u8; expected_pad][..]
            );
            let decoded = decode_mesh_frame(&frame).unwrap();
            assert_eq!(decoded.doc_id, doc_id);
            assert_eq!(decoded.body_name, body_name);
            assert_eq!(decoded.face_ids, vec![5, 5, 5]);
            assert_eq!(decoded.edge_ids, vec![3, 3]);
        }

        // Trailing garbage bytes rejected
        let mut with_trailing = encode_mesh_frame("doc", "body", 1, &mesh).unwrap();
        with_trailing.extend_from_slice(&[0u8; 4]);
        assert!(decode_mesh_frame(&with_trailing).is_err());

        // Invalid UTF-8 in doc_id rejected
        let mut bad_utf8 = encode_mesh_frame("abcd", "efgh", 1, &mesh).unwrap();
        bad_utf8[24] = 0xFF;
        assert!(decode_mesh_frame(&bad_utf8).is_err());

        // Out-of-bounds mesh rejected by encoder
        let bad_mesh = TessellatedMesh {
            positions: vec![0.0, 0.0, 0.0],
            normals: vec![0.0, 0.0, 1.0],
            indices: vec![0, 1, 2],
            face_ranges: Vec::new(),
            edge_polylines: Vec::new(),
        };
        assert!(encode_mesh_frame("doc", "body", 1, &bad_mesh).is_err());
    }

    #[test]
    fn selection_state_serde_handles_optional_and_populated_bodies() {
        let legacy_json = r#"{"type":"selection_state","doc_id":"doc_1","items":[]}"#;
        let decoded: WsServerMessage = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            decoded,
            WsServerMessage::SelectionState {
                doc_id: "doc_1".to_string(),
                items: Vec::new(),
                bodies: Vec::new(),
            }
        );

        let serialized_empty = serde_json::to_string(&decoded).unwrap();
        assert!(!serialized_empty.contains("\"bodies\""));

        let populated = WsServerMessage::SelectionState {
            doc_id: "doc_1".to_string(),
            items: Vec::new(),
            bodies: vec!["body_1".to_string(), "body_0".to_string()],
        };
        let serialized_pop = serde_json::to_string(&populated).unwrap();
        assert!(serialized_pop.contains(r#""bodies":["body_1","body_0"]"#));
        let roundtrip: WsServerMessage = serde_json::from_str(&serialized_pop).unwrap();
        assert_eq!(roundtrip, populated);
    }
}

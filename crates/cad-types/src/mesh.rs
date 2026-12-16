use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Triangle index slice within [`TessellatedMesh::indices`] belonging to a single B-Rep face.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FaceMeshRange {
    pub face_index: u32,
    pub start_tri: u32,
    pub tri_count: u32,
}

/// Sampled 3D polyline points (`[x, y, z, ...]`) belonging to a single B-Rep edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EdgePolyline {
    pub edge_index: u32,
    pub points: Vec<f32>,
}

/// Indexed triangle mesh and edge polylines extracted from a B-Rep shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TessellatedMesh {
    pub positions: Vec<f32>,
    pub normals: Vec<f32>,
    pub indices: Vec<u32>,
    pub face_ranges: Vec<FaceMeshRange>,
    pub edge_polylines: Vec<EdgePolyline>,
}

impl TessellatedMesh {
    /// Validates buffer lengths, vertex index bounds, and face triangle range bounds.
    pub fn validate_invariants(&self) -> Result<(), String> {
        if self.positions.len() != self.normals.len() {
            return Err(format!(
                "positions length ({}) does not match normals length ({})",
                self.positions.len(),
                self.normals.len()
            ));
        }
        if !self.positions.len().is_multiple_of(3) {
            return Err(format!(
                "positions length ({}) must be a multiple of 3",
                self.positions.len()
            ));
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(format!(
                "indices length ({}) must be a multiple of 3",
                self.indices.len()
            ));
        }

        let vertex_count = self.positions.len() / 3;
        for (i, &idx) in self.indices.iter().enumerate() {
            if (idx as usize) >= vertex_count {
                return Err(format!(
                    "index[{i}] = {idx} is out of bounds for {vertex_count} vertices"
                ));
            }
        }

        let tri_total = self.indices.len() / 3;
        for range in &self.face_ranges {
            let end_tri = (range.start_tri as usize)
                .checked_add(range.tri_count as usize)
                .ok_or_else(|| {
                    format!(
                        "face {} range overflow: start_tri={} + tri_count={}",
                        range.face_index, range.start_tri, range.tri_count
                    )
                })?;
            if end_tri > tri_total {
                return Err(format!(
                    "face {} triangle range [{}..{}) exceeds total triangles ({tri_total})",
                    range.face_index, range.start_tri, end_tri
                ));
            }
        }

        for poly in &self.edge_polylines {
            if !poly.points.len().is_multiple_of(3) {
                return Err(format!(
                    "edge {} polyline points length ({}) must be a multiple of 3",
                    poly.edge_index,
                    poly.points.len()
                ));
            }
        }

        Ok(())
    }
}

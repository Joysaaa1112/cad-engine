use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::TopoKind;

/// Standard orthographic or isometric camera presets for headless rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum ViewPreset {
    #[default]
    Iso,
    Front,
    Back,
    Top,
    Bottom,
    Right,
    Left,
}

/// Section-cut plane specification used during headless inspection renders.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SectionPlane {
    pub origin: [f64; 3],
    pub normal: [f64; 3],
}

/// 3D world-space topological label projected onto rendered PNG overlays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OverlayLabel3D {
    pub text: String,
    pub kind: TopoKind,
    pub position: [f64; 3],
}

/// Headless render configuration passed from `cad-mcp` to `cad-render`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RenderRequest {
    pub preset: ViewPreset,
    pub camera_eye: Option<[f64; 3]>,
    pub camera_target: Option<[f64; 3]>,
    pub width: u32,
    pub height: u32,
    pub overlay_tnp_labels: bool,
    pub section_plane: Option<SectionPlane>,
    pub highlight_face_indices: Vec<u32>,
    pub highlight_edge_indices: Vec<u32>,
}

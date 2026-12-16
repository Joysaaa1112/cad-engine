//! Headless `wgpu` offscreen renderer with section-plane clipping and 2D TNP label overlays.

mod overlay;
mod renderer;

pub use overlay::PlacedLabel;
pub use renderer::{HeadlessRenderer, RenderOutput};

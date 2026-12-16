use std::collections::HashSet;
use std::sync::{mpsc, Mutex, OnceLock};

use bytemuck::{Pod, Zeroable};
use cad_types::{
    KernelError, KernelErrorCode, OverlayLabel3D, RenderRequest, SectionPlane, TessellatedMesh,
    ViewPreset,
};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::overlay::{draw_tnp_overlays, PlacedLabel};

const MAX_RENDER_DIM: u32 = 4096;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 0.91,
    g: 0.93,
    b: 0.95,
    a: 1.0,
};

/// Result produced by [`HeadlessRenderer::render_mesh`].
#[derive(Debug, Clone)]
pub struct RenderOutput {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub visible_labels: Vec<PlacedLabel>,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    section_plane: [f32; 4],
    section_enabled: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct SolidVertex {
    pos: [f32; 3],
    norm: [f32; 3],
    highlight: f32,
}

impl SolidVertex {
    const ATTRS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct EdgeVertex {
    pos: [f32; 3],
    highlight: f32,
}

impl EdgeVertex {
    const ATTRS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32];

    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRS,
        }
    }
}

/// Thread-safe (`Send + Sync`), windowless offscreen `wgpu` renderer with WARP software fallback.
pub struct HeadlessRenderer {
    solid_pipeline: wgpu::RenderPipeline,
    edge_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    queue: wgpu::Queue,
    device: wgpu::Device,
    backend_info: String,
}

static WGPU_INSTANCE: OnceLock<wgpu::Instance> = OnceLock::new();
static INIT_LOCK: Mutex<()> = Mutex::new(());

fn shared_wgpu_instance() -> &'static wgpu::Instance {
    WGPU_INSTANCE.get_or_init(|| wgpu::Instance::new(&wgpu::InstanceDescriptor::default()))
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<HeadlessRenderer>();
};

impl HeadlessRenderer {
    /// Initializes an offscreen renderer, preferring a hardware GPU and falling back to software.
    pub fn new() -> Result<Self, KernelError> {
        match Self::init_with_fallback(false) {
            Ok(renderer) => Ok(renderer),
            Err(hw_err) => Self::init_with_fallback(true).map_err(|sw_err| {
                KernelError::new(
                    KernelErrorCode::NotFound,
                    format!(
                        "failed to initialize headless wgpu renderer (hardware: {}; software fallback: {})",
                        hw_err.message, sw_err.message
                    ),
                )
            }),
        }
    }

    /// Initializes an offscreen renderer forcing the software adapter (e.g., Windows WARP).
    pub fn new_software() -> Result<Self, KernelError> {
        Self::init_with_fallback(true)
    }

    /// Returns a human-readable description of the active `wgpu` adapter and backend.
    pub fn backend_info(&self) -> String {
        self.backend_info.clone()
    }

    fn init_with_fallback(force_fallback_adapter: bool) -> Result<Self, KernelError> {
        // Serialize instance/adapter/device/pipeline initialization so Windows GPU/Vulkan ICDs
        // and FXC/DXC shader compilers do not race during concurrent multi-thread startup.
        let _guard = INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let instance = shared_wgpu_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: if force_fallback_adapter {
                wgpu::PowerPreference::None
            } else {
                wgpu::PowerPreference::HighPerformance
            },
            force_fallback_adapter,
            compatible_surface: None,
        }))
        .ok_or_else(|| {
            KernelError::new(
                KernelErrorCode::NotFound,
                format!(
                    "no suitable wgpu adapter found (force_fallback_adapter={force_fallback_adapter})"
                ),
            )
        })?;

        let info = adapter.get_info();
        let backend_info = format!(
            "{} ({:?}, {:?}, vendor=0x{:04x}, device=0x{:04x})",
            info.name, info.backend, info.device_type, info.vendor, info.device
        );

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("cad_render_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|e| {
            KernelError::new(
                KernelErrorCode::IoError,
                format!("wgpu request_device failed for {backend_info}: {e}"),
            )
        })?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cad_render_shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cad_render_uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Uniforms>() as u64),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cad_render_pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let solid_pipeline = Self::create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "cad_render_solid_pipeline",
            "vs_solid",
            "fs_solid",
            SolidVertex::layout(),
            wgpu::PrimitiveTopology::TriangleList,
            wgpu::CompareFunction::Less,
        );

        let edge_pipeline = Self::create_pipeline(
            &device,
            &pipeline_layout,
            &shader,
            "cad_render_edge_pipeline",
            "vs_edge",
            "fs_edge",
            EdgeVertex::layout(),
            wgpu::PrimitiveTopology::LineList,
            wgpu::CompareFunction::LessEqual,
        );

        Ok(Self {
            device,
            queue,
            solid_pipeline,
            edge_pipeline,
            bind_group_layout,
            backend_info,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_pipeline(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        label: &str,
        vs_entry: &str,
        fs_entry: &str,
        vertex_layout: wgpu::VertexBufferLayout<'_>,
        topology: wgpu::PrimitiveTopology,
        depth_compare: wgpu::CompareFunction,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(vs_entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[vertex_layout],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fs_entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    }

    /// Renders a tessellated B-Rep mesh offscreen into RGBA8 PNG bytes with optional section cut and TNP labels.
    pub fn render_mesh(
        &self,
        mesh: &TessellatedMesh,
        labels: &[OverlayLabel3D],
        request: &RenderRequest,
    ) -> Result<RenderOutput, KernelError> {
        validate_inputs(mesh, request)?;

        let section = request
            .section_plane
            .map(normalize_section_plane)
            .transpose()?;
        let (eye, view_proj) = compute_camera(mesh, request)?;

        let uniforms = Uniforms {
            view_proj: view_proj.to_cols_array_2d(),
            camera_pos: [eye.x, eye.y, eye.z, 1.0],
            section_plane: match section {
                Some((n, d)) => [n.x, n.y, n.z, d],
                None => [0.0, 0.0, 0.0, 0.0],
            },
            section_enabled: u32::from(section.is_some()),
            _pad: [0; 3],
        };

        let solid_vertices = build_solid_vertices(mesh, &request.highlight_face_indices);
        let edge_vertices = build_edge_vertices(mesh, &request.highlight_edge_indices);

        let mut rgba = self.render_gpu_pass(
            request.width,
            request.height,
            &uniforms,
            &solid_vertices,
            &edge_vertices,
        )?;

        let visible_labels = if request.overlay_tnp_labels {
            draw_tnp_overlays(
                &mut rgba,
                request.width,
                request.height,
                labels,
                view_proj,
                section,
            )
        } else {
            Vec::new()
        };

        let png_bytes = encode_png(request.width, request.height, &rgba)?;

        Ok(RenderOutput {
            png_bytes,
            width: request.width,
            height: request.height,
            visible_labels,
        })
    }

    fn render_gpu_pass(
        &self,
        width: u32,
        height: u32,
        uniforms: &Uniforms,
        solid_vertices: &[SolidVertex],
        edge_vertices: &[EdgeVertex],
    ) -> Result<Vec<u8>, KernelError> {
        let uniform_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("cad_render_uniforms"),
                contents: bytemuck::bytes_of(uniforms),
                usage: wgpu::BufferUsages::UNIFORM,
            });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cad_render_uniform_bg"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let solid_buffer = (!solid_vertices.is_empty()).then(|| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cad_render_solid_vb"),
                    contents: bytemuck::cast_slice(solid_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });

        let edge_buffer = (!edge_vertices.is_empty()).then(|| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("cad_render_edge_vb"),
                    contents: bytemuck::cast_slice(edge_vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });

        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let color_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cad_render_color_target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let depth_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cad_render_depth_target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded_bytes_per_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let staging_size = u64::from(padded_bytes_per_row) * u64::from(height);

        let staging_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cad_render_readback_staging"),
            size: staging_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("cad_render_encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("cad_render_main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(CLEAR_COLOR),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            pass.set_bind_group(0, &bind_group, &[]);

            if let Some(vb) = &solid_buffer {
                pass.set_pipeline(&self.solid_pipeline);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..solid_vertices.len() as u32, 0..1);
            }

            if let Some(vb) = &edge_buffer {
                pass.set_pipeline(&self.edge_pipeline);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..edge_vertices.len() as u32, 0..1);
            }
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            extent,
        );

        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| {
                KernelError::new(
                    KernelErrorCode::IoError,
                    format!("staging readback channel closed: {e}"),
                )
            })?
            .map_err(|e| {
                KernelError::new(
                    KernelErrorCode::IoError,
                    format!("staging buffer map failed: {e}"),
                )
            })?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((unpadded_bytes_per_row * height) as usize);
        for row in 0..height as usize {
            let start = row * padded_bytes_per_row as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded_bytes_per_row as usize]);
        }
        drop(mapped);
        staging_buffer.unmap();

        Ok(rgba)
    }
}

fn validate_inputs(mesh: &TessellatedMesh, request: &RenderRequest) -> Result<(), KernelError> {
    if request.width == 0
        || request.height == 0
        || request.width > MAX_RENDER_DIM
        || request.height > MAX_RENDER_DIM
    {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            format!(
                "render dimensions {}x{} must be within 1..={MAX_RENDER_DIM}",
                request.width, request.height
            ),
        ));
    }
    mesh.validate_invariants()
        .map_err(|msg| KernelError::new(KernelErrorCode::InvalidInput, msg))?;

    if mesh.positions.iter().any(|v| !v.is_finite())
        || mesh.normals.iter().any(|v| !v.is_finite())
        || mesh
            .edge_polylines
            .iter()
            .any(|p| p.points.iter().any(|v| !v.is_finite()))
    {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            "mesh coordinates and normals must be finite",
        ));
    }

    if let Some(eye) = request.camera_eye {
        if eye.iter().any(|v| !v.is_finite()) {
            return Err(KernelError::new(
                KernelErrorCode::InvalidInput,
                "camera_eye coordinates must be finite",
            ));
        }
    }
    if let Some(target) = request.camera_target {
        if target.iter().any(|v| !v.is_finite()) {
            return Err(KernelError::new(
                KernelErrorCode::InvalidInput,
                "camera_target coordinates must be finite",
            ));
        }
    }
    Ok(())
}

fn normalize_section_plane(plane: SectionPlane) -> Result<(Vec3, f32), KernelError> {
    if plane.origin.iter().any(|v| !v.is_finite()) || plane.normal.iter().any(|v| !v.is_finite()) {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            "section_plane origin and normal must be finite",
        ));
    }
    let raw_n = glam::DVec3::from_array(plane.normal);
    let len = raw_n.length();
    if len <= 1e-6 {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            "section_plane normal must be non-zero",
        ));
    }
    let n = raw_n / len;
    let origin = glam::DVec3::from_array(plane.origin);
    let d = -origin.dot(n);
    Ok((Vec3::new(n.x as f32, n.y as f32, n.z as f32), d as f32))
}

fn compute_camera(
    mesh: &TessellatedMesh,
    request: &RenderRequest,
) -> Result<(Vec3, Mat4), KernelError> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);

    for &[x, y, z] in mesh.positions.as_chunks::<3>().0.iter().chain(
        mesh.edge_polylines
            .iter()
            .flat_map(|e| e.points.as_chunks::<3>().0.iter()),
    ) {
        let p = Vec3::new(x, y, z);
        min = min.min(p);
        max = max.max(p);
    }

    let (center, radius) = if min.x.is_finite() {
        let c = 0.5 * (min + max);
        let r = (0.5 * (max - min).length()).max(1.0);
        (c, r)
    } else {
        (Vec3::ZERO, 1.0)
    };

    let (preset_dir, preset_up) = preset_basis(request.preset);
    let target = request
        .camera_target
        .map(|t| Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32))
        .unwrap_or(center);

    let (eye, up) = match request.camera_eye {
        Some(eye_arr) => {
            let eye = Vec3::new(eye_arr[0] as f32, eye_arr[1] as f32, eye_arr[2] as f32);
            let dir = eye - target;
            if dir.length() <= 1e-6 {
                return Err(KernelError::new(
                    KernelErrorCode::InvalidInput,
                    "camera_eye and camera_target must not coincide",
                ));
            }
            let forward = dir.normalize();
            let up = if forward.dot(Vec3::Z).abs() > 0.99 {
                Vec3::Y
            } else {
                Vec3::Z
            };
            (eye, up)
        }
        None => (target + preset_dir * (radius * 2.6), preset_up),
    };

    let aspect = request.width as f32 / request.height as f32;
    let near = (radius * 0.05).max(0.01);
    let far = (radius * 20.0).max((eye - target).length() + radius * 2.0);
    let view = Mat4::look_at_rh(eye, target, up);
    let proj = Mat4::perspective_rh(40f32.to_radians(), aspect, near, far);
    Ok((eye, proj * view))
}

fn preset_basis(preset: ViewPreset) -> (Vec3, Vec3) {
    match preset {
        ViewPreset::Iso => (Vec3::new(1.0, -1.0, 0.8).normalize(), Vec3::Z),
        ViewPreset::Front => (Vec3::new(0.0, -1.0, 0.0), Vec3::Z),
        ViewPreset::Back => (Vec3::new(0.0, 1.0, 0.0), Vec3::Z),
        ViewPreset::Top => (Vec3::new(0.0, 0.0, 1.0), Vec3::Y),
        ViewPreset::Bottom => (Vec3::new(0.0, 0.0, -1.0), Vec3::NEG_Y),
        ViewPreset::Right => (Vec3::new(1.0, 0.0, 0.0), Vec3::Z),
        ViewPreset::Left => (Vec3::new(-1.0, 0.0, 0.0), Vec3::Z),
    }
}

fn build_solid_vertices(mesh: &TessellatedMesh, highlight_faces: &[u32]) -> Vec<SolidVertex> {
    let tri_total = mesh.indices.len() / 3;
    if tri_total == 0 {
        return Vec::new();
    }

    let hl_set: HashSet<u32> = highlight_faces.iter().copied().collect();
    let mut highlighted_tris = vec![false; tri_total];
    if !hl_set.is_empty() {
        for range in &mesh.face_ranges {
            if hl_set.contains(&range.face_index) {
                let start = range.start_tri as usize;
                let end = start + range.tri_count as usize;
                for flag in &mut highlighted_tris[start..end] {
                    *flag = true;
                }
            }
        }
    }

    let mut vertices = Vec::with_capacity(tri_total * 3);
    for (tri_idx, &is_highlighted) in highlighted_tris.iter().enumerate() {
        let highlight = if is_highlighted { 1.0 } else { 0.0 };
        let base = tri_idx * 3;
        for corner in 0..3 {
            let vi = mesh.indices[base + corner] as usize * 3;
            vertices.push(SolidVertex {
                pos: [
                    mesh.positions[vi],
                    mesh.positions[vi + 1],
                    mesh.positions[vi + 2],
                ],
                norm: [mesh.normals[vi], mesh.normals[vi + 1], mesh.normals[vi + 2]],
                highlight,
            });
        }
    }
    vertices
}

fn build_edge_vertices(mesh: &TessellatedMesh, highlight_edges: &[u32]) -> Vec<EdgeVertex> {
    let hl_set: HashSet<u32> = highlight_edges.iter().copied().collect();
    let mut vertices = Vec::new();
    for poly in &mesh.edge_polylines {
        let pt_count = poly.points.len() / 3;
        if pt_count < 2 {
            continue;
        }
        let highlight = if hl_set.contains(&poly.edge_index) {
            1.0
        } else {
            0.0
        };
        for seg in 0..(pt_count - 1) {
            let a = seg * 3;
            let b = (seg + 1) * 3;
            vertices.push(EdgeVertex {
                pos: [poly.points[a], poly.points[a + 1], poly.points[a + 2]],
                highlight,
            });
            vertices.push(EdgeVertex {
                pos: [poly.points[b], poly.points[b + 1], poly.points[b + 2]],
                highlight,
            });
        }
    }
    vertices
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, KernelError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| {
        KernelError::new(
            KernelErrorCode::IoError,
            format!("PNG header write failed: {e}"),
        )
    })?;
    writer.write_image_data(rgba).map_err(|e| {
        KernelError::new(
            KernelErrorCode::IoError,
            format!("PNG pixel write failed: {e}"),
        )
    })?;
    writer.finish().map_err(|e| {
        KernelError::new(
            KernelErrorCode::IoError,
            format!("PNG stream finalize failed: {e}"),
        )
    })?;
    Ok(out)
}

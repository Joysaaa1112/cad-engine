struct Uniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    section_plane: vec4<f32>,
    section_enabled: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

struct SolidVertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) highlight: f32,
};

struct SolidVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_norm: vec3<f32>,
    @location(2) highlight: f32,
};

@vertex
fn vs_solid(in: SolidVertexIn) -> SolidVertexOut {
    var out: SolidVertexOut;
    out.clip_pos = uniforms.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.world_norm = in.norm;
    out.highlight = in.highlight;
    return out;
}

@fragment
fn fs_solid(in: SolidVertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    if (uniforms.section_enabled != 0u) {
        let signed_dist = dot(in.world_pos, uniforms.section_plane.xyz) + uniforms.section_plane.w;
        if (signed_dist < 0.0) {
            discard;
        }
    }

    let n_len = length(in.world_norm);
    var n = select(vec3<f32>(0.0, 0.0, 1.0), in.world_norm / n_len, n_len > 1e-6);
    if (!front_facing) {
        n = -n;
    }

    let to_cam = uniforms.camera_pos.xyz - in.world_pos;
    let cam_len = length(to_cam);
    let view_dir = select(vec3<f32>(0.0, 0.0, 1.0), to_cam / cam_len, cam_len > 1e-6);

    let key_dir = normalize(vec3<f32>(0.55, -0.65, 0.85));
    let fill_dir = normalize(vec3<f32>(-0.70, 0.50, 0.35));

    let diff_key = max(dot(n, key_dir), 0.0);
    let diff_fill = max(dot(n, fill_dir), 0.0);

    let half_sum = key_dir + view_dir;
    let half_len = length(half_sum);
    let half_vec = select(key_dir, half_sum / half_len, half_len > 1e-6);
    let spec = pow(max(dot(n, half_vec), 0.0), 48.0) * select(0.06, 0.18, front_facing);

    // Linear-space base colors corresponding to CAD steel gray, selection blue, and section coral (#e07a5f).
    let base_steel = vec3<f32>(0.515, 0.578, 0.680);
    let base_highlight = vec3<f32>(0.055, 0.285, 0.900);
    let base_coral = vec3<f32>(0.750, 0.197, 0.114);

    let exterior_base = mix(base_steel, base_highlight, step(0.5, in.highlight));
    let base_color = select(base_coral, exterior_base, front_facing);
    let ambient = select(0.36, 0.24, front_facing);

    let lit_linear = base_color * (ambient + 0.72 * diff_key + 0.30 * diff_fill) + vec3<f32>(spec);
    let srgb = pow(clamp(lit_linear, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    return vec4<f32>(srgb, 1.0);
}

struct EdgeVertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) highlight: f32,
};

struct EdgeVertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) highlight: f32,
};

@vertex
fn vs_edge(in: EdgeVertexIn) -> EdgeVertexOut {
    var out: EdgeVertexOut;
    var clip_pos = uniforms.view_proj * vec4<f32>(in.pos, 1.0);
    clip_pos.z = max(clip_pos.z - 0.0005 * clip_pos.w, 0.0);
    out.clip_pos = clip_pos;
    out.world_pos = in.pos;
    out.highlight = in.highlight;
    return out;
}

@fragment
fn fs_edge(in: EdgeVertexOut) -> @location(0) vec4<f32> {
    if (uniforms.section_enabled != 0u) {
        let signed_dist = dot(in.world_pos, uniforms.section_plane.xyz) + uniforms.section_plane.w;
        if (signed_dist < 0.0) {
            discard;
        }
    }

    // Output directly in sRGB space matching the Rgba8Unorm target:
    // normal edge #1a1d24, highlighted edge #00e5ff.
    let normal_edge = vec3<f32>(26.0 / 255.0, 29.0 / 255.0, 36.0 / 255.0);
    let highlight_edge = vec3<f32>(0.0, 229.0 / 255.0, 1.0);
    let color = mix(normal_edge, highlight_edge, step(0.5, in.highlight));
    return vec4<f32>(color, 1.0);
}

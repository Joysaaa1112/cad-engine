use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{KernelError, KernelErrorCode};

/// Orthonormal 3D datum plane frame in canonical millimeter coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Plane3D {
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub y_axis: [f64; 3],
    pub normal: [f64; 3],
}

impl Default for Plane3D {
    fn default() -> Self {
        Self::xy()
    }
}

impl Plane3D {
    /// Canonical XY plane (`origin = [0,0,0]`, `x = +X`, `y = +Y`, `normal = +Z`).
    pub fn xy() -> Self {
        Self {
            origin: [0.0, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
            normal: [0.0, 0.0, 1.0],
        }
    }

    /// Canonical XZ plane (`origin = [0,0,0]`, `x = +X`, `y = +Z`, `normal = -Y`).
    pub fn xz() -> Self {
        Self {
            origin: [0.0, 0.0, 0.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 0.0, 1.0],
            normal: [0.0, -1.0, 0.0],
        }
    }

    /// Canonical YZ plane (`origin = [0,0,0]`, `x = +Y`, `y = +Z`, `normal = +X`).
    pub fn yz() -> Self {
        Self {
            origin: [0.0, 0.0, 0.0],
            x_axis: [0.0, 1.0, 0.0],
            y_axis: [0.0, 0.0, 1.0],
            normal: [1.0, 0.0, 0.0],
        }
    }

    /// Returns a parallel plane translated by `distance` mm along `self.normal`.
    pub fn offset(&self, distance: f64) -> Plane3D {
        Plane3D {
            origin: [
                self.origin[0] + self.normal[0] * distance,
                self.origin[1] + self.normal[1] * distance,
                self.origin[2] + self.normal[2] * distance,
            ],
            x_axis: self.x_axis,
            y_axis: self.y_axis,
            normal: self.normal,
        }
    }

    /// Builds an orthonormal right-handed plane from an origin, normal, and optional X-axis hint.
    pub fn from_origin_normal(
        origin: [f64; 3],
        normal: [f64; 3],
        x_hint: Option<[f64; 3]>,
    ) -> Result<Plane3D, KernelError> {
        if !is_finite_vec3(origin) {
            return Err(KernelError::new(
                KernelErrorCode::InvalidInput,
                "plane origin contains non-finite coordinates",
            ));
        }

        let n = normalize_vec3(normal, "plane normal")?;

        let mut x_axis = None;
        if let Some(hint) = x_hint {
            if !is_finite_vec3(hint) {
                return Err(KernelError::new(
                    KernelErrorCode::InvalidInput,
                    "plane x_hint contains non-finite coordinates",
                ));
            }
            if let Some(projected) = project_orthogonal_unit(hint, n) {
                x_axis = Some(projected);
            }
        }

        let x_axis = match x_axis {
            Some(x) => x,
            None => {
                let fallback = if n[0].abs() < 0.9 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 1.0, 0.0]
                };
                project_orthogonal_unit(fallback, n).ok_or_else(|| {
                    KernelError::new(
                        KernelErrorCode::InvalidInput,
                        "failed to construct orthogonal plane X axis",
                    )
                })?
            }
        };

        let y_axis = normalize_vec3(cross(n, x_axis), "plane Y axis")?;

        Ok(Plane3D {
            origin,
            x_axis,
            y_axis,
            normal: n,
        })
    }

    /// Evaluates local `(u, v)` plane coordinates in world 3D space.
    pub fn to_world_2d(&self, u: f64, v: f64) -> [f64; 3] {
        [
            self.origin[0] + u * self.x_axis[0] + v * self.y_axis[0],
            self.origin[1] + u * self.x_axis[1] + v * self.y_axis[1],
            self.origin[2] + u * self.x_axis[2] + v * self.y_axis[2],
        ]
    }

    /// Orthogonally projects a 3D world point onto the plane's local `(u, v)` coordinates.
    pub fn project_to_2d(&self, pt: [f64; 3]) -> [f64; 2] {
        let delta = [
            pt[0] - self.origin[0],
            pt[1] - self.origin[1],
            pt[2] - self.origin[2],
        ];
        [dot(delta, self.x_axis), dot(delta, self.y_axis)]
    }
}

/// Volumetric and bounding-box properties computed for a 3D B-Rep solid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MassProperties {
    pub volume_mm3: f64,
    pub surface_area_mm2: f64,
    pub centroid: [f64; 3],
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

/// Closest-distance measurement between two B-Rep shapes or sub-entities.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DistanceResult {
    pub distance_mm: f64,
    pub point_a: [f64; 3],
    pub point_b: [f64; 3],
}

#[inline]
fn is_finite_vec3(v: [f64; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize_vec3(v: [f64; 3], label: &str) -> Result<[f64; 3], KernelError> {
    if !is_finite_vec3(v) {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            format!("{label} contains non-finite coordinates"),
        ));
    }
    let len = dot(v, v).sqrt();
    if len <= 1e-12 {
        return Err(KernelError::new(
            KernelErrorCode::InvalidInput,
            format!("{label} must have non-zero length"),
        ));
    }
    Ok([v[0] / len, v[1] / len, v[2] / len])
}

fn project_orthogonal_unit(v: [f64; 3], unit_normal: [f64; 3]) -> Option<[f64; 3]> {
    let d = dot(v, unit_normal);
    let proj = [
        v[0] - d * unit_normal[0],
        v[1] - d * unit_normal[1],
        v[2] - d * unit_normal[2],
    ];
    let len = dot(proj, proj).sqrt();
    if len <= 1e-12 {
        None
    } else {
        Some([proj[0] / len, proj[1] / len, proj[2] / len])
    }
}

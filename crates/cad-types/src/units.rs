/// Default linear geometric tolerance in canonical millimeters (`mm`).
pub const LINEAR_TOLERANCE_MM: f64 = 1e-6;

/// Default angular geometric tolerance in canonical radians (`rad`).
pub const ANGULAR_TOLERANCE_RAD: f64 = 1e-9;

/// Converts an angle in degrees to canonical radians.
#[inline]
pub fn deg_to_rad(deg: f64) -> f64 {
    deg.to_radians()
}

/// Converts an angle in canonical radians to degrees.
#[inline]
pub fn rad_to_deg(rad: f64) -> f64 {
    rad.to_degrees()
}

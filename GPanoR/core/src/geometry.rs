//! Direction-neutral coordinate helpers for the v0 forward remap.
//!
//! Output canvas coordinates are continuous pixel coordinates on the PTO pano
//! canvas, with the origin at the top-left. Pixel centres are at integer + 0.5.
//! Source coordinates are continuous pixels in the upright source image.
//! Hugin's PTO axes put image +x to the right and image +y downward; the
//! world ray system uses +x right, +y up, +z forward.

use crate::profile::TemplateProfile;

/// A point in the source fisheye image, with its angle from the optical axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LensPoint {
    pub u: f64,
    pub v: f64,
    pub theta_rad: f64,
}

/// A point on the equirectangular pano canvas in continuous pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasPoint {
    pub x: f64,
    pub y: f64,
}

fn normalize(ray: [f64; 3]) -> Option<[f64; 3]> {
    let n = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2]).sqrt();
    if !n.is_finite() || n < 1e-15 {
        return None;
    }
    Some([ray[0] / n, ray[1] / n, ray[2] / n])
}

/// Convert a continuous canvas coordinate to a unit world ray.
/// The template has zero yaw/pitch/roll, so the world and lens frames coincide.
pub fn canvas_to_ray(profile: &TemplateProfile, x: f64, y: f64) -> [f64; 3] {
    let w = f64::from(profile.output.canvas_width);
    let h = f64::from(profile.output.canvas_height);
    let scale = profile.output_scale_px_per_rad();
    let lon = (x - w * 0.5) / scale;
    let lat = -(y - h * 0.5) / scale;
    let (sin_lat, cos_lat) = lat.sin_cos();
    let (sin_lon, cos_lon) = lon.sin_cos();
    [cos_lat * sin_lon, sin_lat, cos_lat * cos_lon]
}

/// Project a world ray into the equidistant fisheye source image.
pub fn ray_to_lens(profile: &TemplateProfile, ray: [f64; 3]) -> Option<LensPoint> {
    let [x, y, z] = normalize(ray)?;
    let theta = z.clamp(-1.0, 1.0).acos();
    let radial = (x * x + y * y).sqrt();
    let f = profile.source_focal_px();
    let (u, v) = if radial < 1e-15 {
        (profile.source.center_x, profile.source.center_y)
    } else {
        let r = f * theta;
        (
            profile.source.center_x + r * (x / radial),
            profile.source.center_y - r * (y / radial),
        )
    };
    Some(LensPoint {
        u,
        v,
        theta_rad: theta,
    })
}

/// Convert a fisheye source coordinate to a unit world ray.
pub fn lens_to_ray(profile: &TemplateProfile, u: f64, v: f64) -> Option<[f64; 3]> {
    let dx = u - profile.source.center_x;
    let dy = v - profile.source.center_y;
    let r = (dx * dx + dy * dy).sqrt();
    if !r.is_finite() {
        return None;
    }
    let theta = r / profile.source_focal_px();
    if r < 1e-15 {
        return Some([0.0, 0.0, 1.0]);
    }
    let (sin_t, cos_t) = theta.sin_cos();
    Some([sin_t * dx / r, -sin_t * dy / r, cos_t])
}

/// Map a canvas coordinate to the source.
pub fn canvas_point_to_lens(profile: &TemplateProfile, x: f64, y: f64) -> Option<LensPoint> {
    ray_to_lens(profile, canvas_to_ray(profile, x, y))
}

/// Map a source coordinate back to the canvas.
pub fn lens_to_canvas(profile: &TemplateProfile, u: f64, v: f64) -> Option<CanvasPoint> {
    let ray = lens_to_ray(profile, u, v)?;
    let [x, y, z] = normalize(ray)?;
    let lon = x.atan2(z);
    let lat = y.clamp(-1.0, 1.0).asin();
    let scale = profile.output_scale_px_per_rad();
    Some(CanvasPoint {
        x: f64::from(profile.output.canvas_width) * 0.5 + lon * scale,
        y: f64::from(profile.output.canvas_height) * 0.5 - lat * scale,
    })
}

/// True when the source coordinate lies inside the raster's half-open extent.
pub fn lens_in_source(profile: &TemplateProfile, p: &LensPoint) -> bool {
    p.theta_rad.is_finite()
        && p.u >= 0.0
        && p.v >= 0.0
        && p.u < f64::from(profile.source.width)
        && p.v < f64::from(profile.source.height)
}

/// Map a pixel centre in the final cropped output back to the source. The
/// template crop is part of the pano canvas, not a new optical origin.
pub fn final_pixel_to_lens(
    profile: &TemplateProfile,
    x: u32,
    y: u32,
) -> Option<LensPoint> {
    if x >= profile.cropped_width() || y >= profile.cropped_height() {
        return None;
    }
    let canvas_x = f64::from(profile.output.crop_left) + f64::from(x) + 0.5;
    let canvas_y = f64::from(profile.output.crop_top) + f64::from(y) + 0.5;
    canvas_point_to_lens(profile, canvas_x, canvas_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> TemplateProfile {
        TemplateProfile::template_v0()
    }

    #[test]
    fn canvas_centre_is_the_lens_centre() {
        let profile = p();
        let l = canvas_point_to_lens(
            &profile,
            f64::from(profile.output.canvas_width) * 0.5,
            f64::from(profile.output.canvas_height) * 0.5,
        )
        .unwrap();
        assert!((l.u - 4128.0).abs() < 1e-9);
        assert!((l.v - 3096.0).abs() < 1e-9);
        assert!(l.theta_rad.abs() < 1e-12);
    }

    #[test]
    fn output_axes_have_the_expected_orientation() {
        let profile = p();
        let w = f64::from(profile.output.canvas_width);
        let h = f64::from(profile.output.canvas_height);
        let step = profile.output_scale_px_per_rad();
        let offset = 100.0_f64.to_radians() * step;
        let right = canvas_point_to_lens(&profile, w * 0.5 + offset, h * 0.5).unwrap();
        let up = canvas_point_to_lens(&profile, w * 0.5, h * 0.5 - offset).unwrap();
        assert!(right.u > 4128.0 && (right.v - 3096.0).abs() < 1e-9);
        assert!(up.v < 3096.0 && (up.u - 4128.0).abs() < 1e-9);
        let d = 100.0_f64.to_radians();
        assert!((right.theta_rad - d).abs() < 1e-12);
        assert!((up.theta_rad - d).abs() < 1e-12);
    }

    #[test]
    fn lens_and_canvas_round_trip() {
        let profile = p();
        let w = f64::from(profile.output.canvas_width);
        let h = f64::from(profile.output.canvas_height);
        for (x, y) in [(w * 0.5, h * 0.5), (0.5, 0.5), (w - 0.5, h - 0.5), (w * 0.25, h * 0.75)] {
            let l = canvas_point_to_lens(&profile, x, y).unwrap();
            let c = lens_to_canvas(&profile, l.u, l.v).unwrap();
            assert!((c.x - x).abs() < 1e-8, "x: {x} -> {}", c.x);
            assert!((c.y - y).abs() < 1e-8, "y: {y} -> {}", c.y);
        }
    }

    #[test]
    fn final_pixel_uses_the_crop_origin() {
        let profile = p();
        let a = final_pixel_to_lens(&profile, 0, 0).unwrap();
        let b = canvas_point_to_lens(
            &profile,
            f64::from(profile.output.crop_left) + 0.5,
            f64::from(profile.output.crop_top) + 0.5,
        )
        .unwrap();
        assert_eq!(a, b);
        assert!(final_pixel_to_lens(&profile, profile.cropped_width(), 0).is_none());
    }

    #[test]
    fn final_crop_extends_beyond_source_at_the_corners() {
        let profile = p();
        let centre = final_pixel_to_lens(&profile, 5303 - 1363, 3108).unwrap();
        assert!(lens_in_source(&profile, &centre));
        let top_left = final_pixel_to_lens(&profile, 0, 0).unwrap();
        let bottom_right =
            final_pixel_to_lens(&profile, profile.cropped_width() - 1, profile.cropped_height() - 1)
                .unwrap();
        assert!(!lens_in_source(&profile, &top_left));
        assert!(!lens_in_source(&profile, &bottom_right));
    }
}

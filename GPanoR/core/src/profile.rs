//! The fixed v0 profile, compiled from the existing GPano template.
//!
//! The template is a static single-image PTO. Its input line uses Hugin lens
//! type `f3` (generic/equidistant fisheye) with zero distortion and centre
//! shift. Its panorama line fixes an equirectangular canvas and a crop. This
//! module encodes those values; a future PTO importer will produce the same
//! structure from a user-calibrated project file.

/// Fisheye projection families supported by the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FisheyeProjection {
    /// `r = f_px * theta`, the generic Hugin/PanoTools fisheye model.
    Equidistant,
}

/// Source lens/image geometry. All pixel coordinates are in the upright
/// full-sensor source image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceLens {
    pub width: u32,
    pub height: u32,
    pub hfov_deg: f64,
    pub center_x: f64,
    pub center_y: f64,
    pub projection: FisheyeProjection,
}

/// Target equirectangular canvas and the ROI crop from the PTO `S` field.
/// `crop_right` and `crop_bottom` are exclusive, matching Hugin's rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputPano {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub hfov_deg: f64,
    pub crop_left: u32,
    pub crop_right: u32,
    pub crop_top: u32,
    pub crop_bottom: u32,
}

/// The GPano field set derived from current GPano's validated/smoke-test
/// fields. Optional pose/initial-view fields are not emitted in v0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpanoFields {
    pub projection_type: &'static str,
    pub use_panorama_viewer: bool,
    pub full_pano_width_pixels: u32,
    pub full_pano_height_pixels: u32,
    pub cropped_area_image_width_pixels: u32,
    pub cropped_area_image_height_pixels: u32,
    pub cropped_area_left_pixels: u32,
    pub cropped_area_top_pixels: u32,
}

/// The fixed v0 camera/lens/output profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemplateProfile {
    pub name: &'static str,
    pub source: SourceLens,
    pub output: OutputPano,
}

impl TemplateProfile {
    /// GFX 50S + Laowa 8–15 mm at 15 mm, from the existing GPano template.
    pub const fn template_v0() -> Self {
        Self {
            name: "fujifilm_gfx_50s__laowa_8-15mm_gfx_15mm__v0",
            source: SourceLens {
                width: 8256,
                height: 6192,
                hfov_deg: 167.358_275_161_193,
                center_x: 4128.0,
                center_y: 3096.0,
                projection: FisheyeProjection::Equidistant,
            },
            output: OutputPano {
                canvas_width: 10606,
                canvas_height: 6216,
                hfov_deg: 215.0,
                crop_left: 1363,
                crop_right: 9196,
                crop_top: 0,
                crop_bottom: 6216,
            },
        }
    }

    pub fn source_hfov_rad(&self) -> f64 {
        self.source.hfov_deg.to_radians()
    }

    /// Equidistant focal scale in source pixels: `(width / 2) / (HFOV / 2)`.
    pub fn source_focal_px(&self) -> f64 {
        0.5 * f64::from(self.source.width) / (0.5 * self.source_hfov_rad())
    }

    pub fn output_hfov_rad(&self) -> f64 {
        self.output.hfov_deg.to_radians()
    }

    /// Hugin derives the equirectangular vertical FOV from the canvas aspect.
    pub fn output_vfov_deg(&self) -> f64 {
        self.output.hfov_deg * f64::from(self.output.canvas_height)
            / f64::from(self.output.canvas_width)
    }

    pub fn output_vfov_rad(&self) -> f64 {
        self.output_vfov_deg().to_radians()
    }

    /// Equirectangular pixels per radian (the same on both axes).
    pub fn output_scale_px_per_rad(&self) -> f64 {
        f64::from(self.output.canvas_width) / self.output_hfov_rad()
    }

    pub fn cropped_width(&self) -> u32 {
        self.output.crop_right - self.output.crop_left
    }

    pub fn cropped_height(&self) -> u32 {
        self.output.crop_bottom - self.output.crop_top
    }

    /// Full 360 x 180 panorama dimensions at the template canvas scale, using
    /// Hugin's truncating integer calculation and centred crop offsets.
    pub fn gpano_fields(&self) -> GpanoFields {
        let out = &self.output;
        let width = out.canvas_width;
        let height = out.canvas_height;

        let full_width = if out.hfov_deg < 360.0 {
            (f64::from(width) * 360.0 / out.hfov_deg) as u32
        } else {
            width
        };
        let vfov = self.output_vfov_deg();
        let full_height = if vfov < 180.0 {
            (f64::from(height) * 180.0 / vfov) as u32
        } else {
            height
        };

        let extra_x = full_width - width;
        let extra_y = full_height - height;

        GpanoFields {
            projection_type: "equirectangular",
            use_panorama_viewer: true,
            full_pano_width_pixels: full_width,
            full_pano_height_pixels: full_height,
            cropped_area_image_width_pixels: self.cropped_width(),
            cropped_area_image_height_pixels: self.cropped_height(),
            cropped_area_left_pixels: out.crop_left + extra_x / 2,
            cropped_area_top_pixels: out.crop_top + extra_y / 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_template_values_are_stable() {
        let p = TemplateProfile::template_v0();
        assert_eq!(p.cropped_width(), 7833);
        assert_eq!(p.cropped_height(), 6216);
        assert!((p.source_focal_px() - 2826.474_849_865_653).abs() < 1e-9);
        assert!((p.output_scale_px_per_rad() - 2826.414_127_980_238).abs() < 1e-9);
        assert!((p.output_vfov_deg() - 126.007_920_045_257_4).abs() < 1e-9);
    }

    #[test]
    fn gpano_dimensions_follow_hugin_formula() {
        let g = TemplateProfile::template_v0().gpano_fields();
        assert_eq!(g.projection_type, "equirectangular");
        assert!(g.use_panorama_viewer);
        assert_eq!(g.full_pano_width_pixels, 17758);
        assert_eq!(g.full_pano_height_pixels, 8879);
        assert_eq!(g.cropped_area_image_width_pixels, 7833);
        assert_eq!(g.cropped_area_image_height_pixels, 6216);
        assert_eq!(g.cropped_area_left_pixels, 4939);
        assert_eq!(g.cropped_area_top_pixels, 1331);
    }
}

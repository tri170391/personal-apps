use std::collections::HashMap;

use thiserror::Error;

use crate::jpeg::{probe_jpeg, JpegError};

/// Google Photo Sphere namespace used by GPano.
pub const GPANO_NAMESPACE: &str = "http://ns.google.com/photos/1.0/panorama/";
const ASPECT_TOLERANCE: f64 = 0.005;

#[derive(Debug, Error, PartialEq)]
pub enum GeometryError {
    #[error("no usable GPano panorama geometry: {0}")]
    NoGpano(String),
    #[error("unsupported projection: {0}")]
    UnsupportedProjection(String),
    #[error("invalid GPano dimensions: {0}")]
    InvalidDimensions(String),
}

#[derive(Debug, Error)]
pub enum SourceError {
    #[error(transparent)]
    Jpeg(#[from] JpegError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationState {
    Ok,
    OkWithWarning,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pose {
    /// Compass heading at the centre of the image. Present for metadata
    /// completeness, but deliberately not used to choose the initial yaw.
    pub heading_deg: Option<f64>,
    /// Pitch above the horizon at the centre of the image.
    pub pitch_deg: Option<f64>,
    /// Roll of the image where a level horizon is 0.
    pub roll_deg: Option<f64>,
}

impl Pose {
    pub fn pitch_rad(&self) -> f64 {
        self.pitch_deg.unwrap_or(0.0).to_radians()
    }

    pub fn roll_rad(&self) -> f64 {
        self.roll_deg.unwrap_or(0.0).to_radians()
    }

    /// Numeric value shown by the horizon correction bar. Missing metadata
    /// reads as zero.
    pub fn horizon_bar_deg(&self) -> f64 {
        self.roll_deg.unwrap_or(0.0)
    }
}

/// Validated source geometry in full-panorama pixel coordinates. All six
/// GPano geometry values have been scaled to the real upright image.
#[derive(Debug, Clone, PartialEq)]
pub struct PanoGeometry {
    pub full_w: f64,
    pub full_h: f64,
    pub crop_w: f64,
    pub crop_h: f64,
    pub left: f64,
    pub top: f64,
    pub source_w: u32,
    pub source_h: u32,
    pub wraps_longitude: bool,
    pub exif_orientation: u16,
    pub pose: Pose,
    pub use_panorama_viewer: Option<bool>,
    pub warnings: Vec<String>,
    pub state: ValidationState,
}

impl PanoGeometry {
    /// Read and validate the geometry of a JPEG source. Source dimensions are
    /// normalised for EXIF Orientation before validation.
    pub fn from_jpeg(bytes: &[u8]) -> Result<Self, SourceError> {
        let probe = probe_jpeg(bytes)?;
        let xmp = probe
            .xmp
            .as_deref()
            .ok_or_else(|| GeometryError::NoGpano("no XMP packet".into()))?;
        Ok(parse_gpano_xml(
            xmp,
            probe.oriented_width,
            probe.oriented_height,
            probe.exif_orientation.unwrap_or(1),
        )?)
    }

    /// A full 360 by 180 sphere is present in source pixels. This is used
    /// for warnings and for choosing a seam-aware fast path.
    pub fn covers_full_sphere(&self) -> bool {
        self.wraps_longitude
            && (self.crop_w - self.full_w).abs() <= self.full_w * ASPECT_TOLERANCE
            && (self.crop_h - self.full_h).abs() <= self.full_h * ASPECT_TOLERANCE
            && self.top.abs() <= self.full_h * ASPECT_TOLERANCE
    }
}

impl PanoGeometry {
    fn from_props(
        props: &HashMap<String, String>,
        source_w: u32,
        source_h: u32,
        exif_orientation: u16,
    ) -> Result<Self, GeometryError> {
        let projection = props
            .get("ProjectionType")
            .ok_or_else(|| GeometryError::NoGpano("ProjectionType is missing".into()))?
            .trim();
        if !projection.eq_ignore_ascii_case("equirectangular") {
            return Err(GeometryError::UnsupportedProjection(projection.to_owned()));
        }

        let full_w = require_number(props, "FullPanoWidthPixels")?;
        let full_h = require_number(props, "FullPanoHeightPixels")?;
        let crop_w = require_number(props, "CroppedAreaImageWidthPixels")?;
        let crop_h = require_number(props, "CroppedAreaImageHeightPixels")?;
        let left = require_number(props, "CroppedAreaLeftPixels")?;
        let top = require_number(props, "CroppedAreaTopPixels")?;

        if full_w <= 0.0
            || full_h <= 0.0
            || crop_w <= 0.0
            || crop_h <= 0.0
            || source_w == 0
            || source_h == 0
        {
            return Err(GeometryError::InvalidDimensions(
                "all dimensions must be positive".into(),
            ));
        }
        if ((full_w / full_h) - 2.0).abs() > 2.0 * ASPECT_TOLERANCE {
            return Err(GeometryError::InvalidDimensions(
                "FullPanoWidthPixels/FullPanoHeightPixels must be 2:1".into(),
            ));
        }

        let scale_x = source_w as f64 / crop_w;
        let scale_y = source_h as f64 / crop_h;
        if (scale_x - scale_y).abs() > ASPECT_TOLERANCE * ((scale_x + scale_y).abs() / 2.0) {
            return Err(GeometryError::InvalidDimensions(format!(
                "crop aspect does not match the actual image ({:.6} vs {:.6})",
                scale_x, scale_y
            )));
        }

        let scaled = ScaledGeometry {
            full_w: full_w * scale_x,
            full_h: full_h * scale_y,
            crop_w: crop_w * scale_x,
            crop_h: crop_h * scale_y,
            left: left * scale_x,
            top: top * scale_y,
        };
        let wraps_longitude =
            (scaled.crop_w - scaled.full_w).abs() <= scaled.full_w * ASPECT_TOLERANCE;

        let mut warnings = Vec::new();
        if exif_orientation != 1 {
            warnings.push(format!(
                "EXIF Orientation {exif_orientation} was normalised to the upright frame"
            ));
        }
        if (scale_x - 1.0).abs() > 1e-9 || (scale_y - 1.0).abs() > 1e-9 {
            warnings.push(format!(
                "GPano geometry was scaled with the source: scale_x={scale_x:.6}, scale_y={scale_y:.6}"
            ));
        }
        if ((scaled.full_w / scaled.full_h) - 2.0).abs() > 2.0 * ASPECT_TOLERANCE {
            warnings.push("scaled FullPano aspect differs from 2:1 beyond tolerance".into());
        }
        if !(wraps_longitude
            && (scaled.crop_h - scaled.full_h).abs() <= scaled.full_h * ASPECT_TOLERANCE
            && scaled.top.abs() <= scaled.full_h * ASPECT_TOLERANCE)
        {
            warnings.push("partial panorama coverage; the view is limited to the source crop".into());
        }

        let use_panorama_viewer = parse_optional_bool(props, "UsePanoramaViewer", &mut warnings);
        if use_panorama_viewer == Some(false) {
            warnings.push("UsePanoramaViewer is false".into());
        }

        let pose = Pose {
            heading_deg: parse_pose_value(props, "PoseHeadingDegrees", 0.0, 360.0, true, &mut warnings),
            pitch_deg: parse_pose_value(props, "PosePitchDegrees", -90.0, 90.0, false, &mut warnings),
            roll_deg: parse_pose_value(props, "PoseRollDegrees", -180.0, 180.0, false, &mut warnings),
        };

        let state = if warnings.is_empty() {
            ValidationState::Ok
        } else {
            ValidationState::OkWithWarning
        };

        Ok(Self {
            full_w: scaled.full_w,
            full_h: scaled.full_h,
            crop_w: scaled.crop_w,
            crop_h: scaled.crop_h,
            left: scaled.left,
            top: scaled.top,
            source_w,
            source_h,
            wraps_longitude,
            exif_orientation,
            pose,
            use_panorama_viewer,
            warnings,
            state,
        })
    }
}

struct ScaledGeometry {
    full_w: f64,
    full_h: f64,
    crop_w: f64,
    crop_h: f64,
    left: f64,
    top: f64,
}

fn require_number(props: &HashMap<String, String>, name: &str) -> Result<f64, GeometryError> {
    let raw = props
        .get(name)
        .ok_or_else(|| GeometryError::NoGpano(format!("{name} is missing")))?;
    let value = raw.trim().parse::<f64>().map_err(|_| {
        GeometryError::NoGpano(format!("{name} is not a valid number: {raw:?}"))
    })?;
    if !value.is_finite() {
        return Err(GeometryError::NoGpano(format!("{name} is not finite")));
    }
    Ok(value)
}

fn parse_optional_bool(
    props: &HashMap<String, String>,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<bool> {
    let raw = props.get(name)?.trim();
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => {
            warnings.push(format!("{name} has an unrecognised boolean value: {raw:?}"));
            None
        }
    }
}

fn parse_pose_value(
    props: &HashMap<String, String>,
    name: &str,
    min: f64,
    max: f64,
    exclusive_max: bool,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    let raw = props.get(name)?.trim();
    let Ok(value) = raw.parse::<f64>() else {
        warnings.push(format!("{name} is not a valid number: {raw:?}"));
        return None;
    };
    if !value.is_finite() {
        warnings.push(format!("{name} is not finite"));
        return None;
    }
    let at_max = if exclusive_max { value >= max } else { value > max };
    if value < min || at_max {
        warnings.push(format!("{name} is outside its GPano range: {value}"));
        return None;
    }
    Some(value)
}

fn gpano_properties(xml: &str) -> Result<HashMap<String, String>, GeometryError> {
    let xml = xml.trim_matches('\0');
    if let Err(error) = crate::xml_guard::check_depth(xml) {
        return Err(GeometryError::NoGpano(format!(
            "XMP packet nesting is unsupported: {error}"
        )));
    }
    let document = roxmltree::Document::parse(xml).map_err(|error| {
        GeometryError::NoGpano(format!("XMP packet is not parseable XML: {error}"))
    })?;
    let mut props = HashMap::new();
    for node in document.descendants() {
        for attribute in node.attributes() {
            if attribute.namespace() == Some(GPANO_NAMESPACE) {
                props
                    .entry(attribute.name().to_owned())
                    .or_insert_with(|| attribute.value().trim().to_owned());
            }
        }
        if node.is_element() && node.tag_name().namespace() == Some(GPANO_NAMESPACE) {
            if let Some(text) = node.text() {
                let text = text.trim();
                if !text.is_empty() {
                    props
                        .entry(node.tag_name().name().to_owned())
                        .or_insert_with(|| text.to_owned());
                }
            }
        }
    }
    Ok(props)
}

/// Parse and validate GPano geometry from an XMP packet. `source_w` and
/// `source_h` are the upright source dimensions after applying EXIF
/// Orientation to the file's stored dimensions.
pub fn parse_gpano_xml(
    xml: &str,
    source_w: u32,
    source_h: u32,
    exif_orientation: u16,
) -> Result<PanoGeometry, GeometryError> {
    let props = gpano_properties(xml)?;
    PanoGeometry::from_props(&props, source_w, source_h, exif_orientation)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xmp_with_attrs(attrs: &[(&str, &str)]) -> String {
        let mut attributes = String::new();
        for (name, value) in attrs {
            attributes.push_str(&format!(" GPano:{name}=\"{value}\""));
        }
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:GPano=\"{GPANO_NAMESPACE}\"{attributes}/></rdf:RDF></x:xmpmeta>"
        )
    }

    fn base_attrs() -> Vec<(&'static str, &'static str)> {
        vec![
            ("ProjectionType", "equirectangular"),
            ("FullPanoWidthPixels", "8000"),
            ("FullPanoHeightPixels", "4000"),
            ("CroppedAreaImageWidthPixels", "8000"),
            ("CroppedAreaImageHeightPixels", "4000"),
            ("CroppedAreaLeftPixels", "0"),
            ("CroppedAreaTopPixels", "0"),
        ]
    }

    #[test]
    fn parses_a_full_sphere() {
        let geometry = parse_gpano_xml(&xmp_with_attrs(&base_attrs()), 8000, 4000, 1).unwrap();
        assert!(geometry.wraps_longitude);
        assert_eq!(geometry.full_w, 8000.0);
        assert_eq!(geometry.crop_w, 8000.0);
        assert_eq!(geometry.state, ValidationState::Ok);
        assert!(geometry.warnings.is_empty());
        assert!(geometry.covers_full_sphere());
    }

    #[test]
    fn absent_gpano_is_rejected() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">Pano</dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        assert!(matches!(
            parse_gpano_xml(xml, 8000, 4000, 1),
            Err(GeometryError::NoGpano(_))
        ));
    }

    #[test]
    fn unsupported_projection_is_rejected() {
        let mut attrs = base_attrs();
        attrs[0].1 = "cylindrical";
        assert_eq!(
            parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 1),
            Err(GeometryError::UnsupportedProjection("cylindrical".into()))
        );
    }

    #[test]
    fn bad_full_aspect_is_rejected() {
        let mut attrs = base_attrs();
        attrs[2].1 = "3000";
        assert!(matches!(
            parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 1),
            Err(GeometryError::InvalidDimensions(_))
        ));
    }

    #[test]
    fn crop_aspect_mismatch_is_rejected() {
        let mut attrs = base_attrs();
        attrs[4].1 = "3000";
        assert!(matches!(
            parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 1),
            Err(GeometryError::InvalidDimensions(_))
        ));
    }

    #[test]
    fn metadata_is_scaled_when_the_image_was_resized() {
        let mut attrs = base_attrs();
        attrs[1].1 = "16000";
        attrs[2].1 = "8000";
        attrs[3].1 = "16000";
        attrs[4].1 = "8000";
        let geometry = parse_gpano_xml(&xmp_with_attrs(&attrs), 4000, 2000, 1).unwrap();
        assert_eq!(geometry.full_w, 4000.0);
        assert_eq!(geometry.full_h, 2000.0);
        assert_eq!(geometry.crop_w, 4000.0);
        assert_eq!(geometry.crop_h, 2000.0);
        assert!(geometry.wraps_longitude);
        assert_eq!(geometry.state, ValidationState::OkWithWarning);
        assert!(geometry.warnings.iter().any(|warning| warning.contains("scaled")));
    }

    #[test]
    fn full_width_with_an_offset_still_wraps() {
        let mut attrs = base_attrs();
        attrs[5].1 = "2000";
        let geometry = parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 1).unwrap();
        assert!(geometry.wraps_longitude);
        assert!(geometry.covers_full_sphere());
    }

    #[test]
    fn partial_crop_does_not_wrap() {
        let mut attrs = base_attrs();
        attrs[3].1 = "4000";
        attrs[4].1 = "2000";
        attrs[5].1 = "1000";
        attrs[6].1 = "1000";
        let geometry = parse_gpano_xml(&xmp_with_attrs(&attrs), 4000, 2000, 1).unwrap();
        assert!(!geometry.wraps_longitude);
        assert!(!geometry.covers_full_sphere());
        assert_eq!(geometry.state, ValidationState::OkWithWarning);
    }

    #[test]
    fn pose_is_read_and_normalised_orientation_is_warned_about() {
        let mut attrs = base_attrs();
        attrs.push(("PosePitchDegrees", "3"));
        attrs.push(("PoseRollDegrees", "5"));
        attrs.push(("UsePanoramaViewer", "False"));
        let geometry = parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 6).unwrap();
        assert_eq!(geometry.pose.pitch_deg, Some(3.0));
        assert_eq!(geometry.pose.roll_deg, Some(5.0));
        assert_eq!(geometry.pose.horizon_bar_deg(), 5.0);
        assert_eq!(geometry.use_panorama_viewer, Some(false));
        assert!(geometry.warnings.iter().any(|warning| warning.contains("EXIF Orientation")));
        assert!(geometry.warnings.iter().any(|warning| warning.contains("UsePanoramaViewer")));
    }

    #[test]
    fn invalid_pose_values_are_warned_about_and_ignored() {
        let mut attrs = base_attrs();
        attrs.push(("PosePitchDegrees", "95"));
        attrs.push(("PoseRollDegrees", "not-a-number"));
        let geometry = parse_gpano_xml(&xmp_with_attrs(&attrs), 8000, 4000, 1).unwrap();
        assert_eq!(geometry.pose.pitch_deg, None);
        assert_eq!(geometry.pose.roll_deg, None);
        assert_eq!(geometry.pose.horizon_bar_deg(), 0.0);
        assert!(geometry.warnings.iter().any(|warning| warning.contains("PosePitchDegrees")));
        assert!(geometry.warnings.iter().any(|warning| warning.contains("PoseRollDegrees")));
    }

    #[test]
    fn gpano_properties_can_be_elements() {
        let xml = format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:GPano=\"{GPANO_NAMESPACE}\">\
             <GPano:ProjectionType>equirectangular</GPano:ProjectionType>\
             <GPano:FullPanoWidthPixels>8000</GPano:FullPanoWidthPixels>\
             <GPano:FullPanoHeightPixels>4000</GPano:FullPanoHeightPixels>\
             <GPano:CroppedAreaImageWidthPixels>8000</GPano:CroppedAreaImageWidthPixels>\
             <GPano:CroppedAreaImageHeightPixels>4000</GPano:CroppedAreaImageHeightPixels>\
             <GPano:CroppedAreaLeftPixels>0</GPano:CroppedAreaLeftPixels>\
             <GPano:CroppedAreaTopPixels>0</GPano:CroppedAreaTopPixels>\
            </rdf:Description></rdf:RDF></x:xmpmeta>"
        );
        let geometry = parse_gpano_xml(&xml, 8000, 4000, 1).unwrap();
        assert_eq!(geometry.full_w, 8000.0);
        assert!(geometry.wraps_longitude);
    }
}

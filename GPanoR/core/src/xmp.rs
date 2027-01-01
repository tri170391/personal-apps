//! GPano XMP packet generation. The field set is the one validated by current
//! GPano; values come from the fixed profile, not from the old JPEG.

use crate::profile::GpanoFields;

pub const XMP_APP1_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// Build a complete XMP packet with one rdf:Description carrying the GPano
/// namespace. No optional pose/initial-view fields are emitted in v0.
pub fn gpano_xmp(g: &GpanoFields) -> String {
    format!(
        concat!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "  <rdf:Description rdf:about=\"\" xmlns:GPano=\"http://ns.google.com/photos/1.0/panorama/\"\n",
            "    GPano:ProjectionType=\"{projection}\"\n",
            "    GPano:UsePanoramaViewer=\"{viewer}\"\n",
            "    GPano:FullPanoWidthPixels=\"{full_w}\"\n",
            "    GPano:FullPanoHeightPixels=\"{full_h}\"\n",
            "    GPano:CroppedAreaImageWidthPixels=\"{crop_w}\"\n",
            "    GPano:CroppedAreaImageHeightPixels=\"{crop_h}\"\n",
            "    GPano:CroppedAreaLeftPixels=\"{left}\"\n",
            "    GPano:CroppedAreaTopPixels=\"{top}\"\n",
            "  />\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
            "<?xpacket end=\"w\"?>"
        ),
        projection = g.projection_type,
        viewer = if g.use_panorama_viewer { "True" } else { "False" },
        full_w = g.full_pano_width_pixels,
        full_h = g.full_pano_height_pixels,
        crop_w = g.cropped_area_image_width_pixels,
        crop_h = g.cropped_area_image_height_pixels,
        left = g.cropped_area_left_pixels,
        top = g.cropped_area_top_pixels,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::TemplateProfile;

    #[test]
    fn fixed_profile_packet_contains_all_validated_fields() {
        let g = TemplateProfile::template_v0().gpano_fields();
        let xmp = gpano_xmp(&g);
        for needle in [
            "GPano:ProjectionType=\"equirectangular\"",
            "GPano:UsePanoramaViewer=\"True\"",
            "GPano:FullPanoWidthPixels=\"17758\"",
            "GPano:FullPanoHeightPixels=\"8879\"",
            "GPano:CroppedAreaImageWidthPixels=\"7833\"",
            "GPano:CroppedAreaImageHeightPixels=\"6216\"",
            "GPano:CroppedAreaLeftPixels=\"4939\"",
            "GPano:CroppedAreaTopPixels=\"1331\"",
        ] {
            assert!(xmp.contains(needle), "missing {needle}");
        }
        assert!(!xmp.contains("PoseHeadingDegrees"));
    }
}

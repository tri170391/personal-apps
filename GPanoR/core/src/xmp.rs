//! GPano XMP packet generation. The field set is the one validated by current
//! GPano; values come from the fixed profile, not from the old JPEG.

use xmpkit::{register_namespace, XmpMeta, XmpValue};

use crate::profile::GpanoFields;

pub const XMP_APP1_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub const GPANO_NAMESPACE: &str = "http://ns.google.com/photos/1.0/panorama/";
const MAX_APP1_PAYLOAD: usize = 65_533;
pub const MAX_XMP_PACKET_BYTES: usize = MAX_APP1_PAYLOAD - XMP_APP1_PREFIX.len();

#[derive(Debug, Clone)]
pub struct XmpBuild {
    pub packet: String,
    pub warnings: Vec<String>,
}

/// Build the output XMP packet. If the source contains an XMP packet, preserve
/// its non-GPano properties, remove all GPano properties, add the fixed GPano
/// fields, and update XMP properties that describe the old raster. A source
/// packet that cannot be parsed or merged is dropped with a warning rather
/// than failing the image conversion; the GPano-only packet is still written.
pub fn output_xmp(source: Option<&[u8]>, g: &GpanoFields) -> XmpBuild {
    let Some(source) = source.filter(|bytes| !bytes.is_empty()) else {
        return XmpBuild {
            packet: gpano_xmp(g),
            warnings: Vec::new(),
        };
    };
    let text = match std::str::from_utf8(source) {
        Ok(text) => text,
        Err(_) => {
            return fallback_xmp(
                g,
                "source XMP is not valid UTF-8; wrote GPano-only XMP".into(),
            );
        }
    };
    match merge_source_xmp(text, g) {
        Ok(packet) if packet.len() <= MAX_XMP_PACKET_BYTES => XmpBuild {
            packet,
            warnings: Vec::new(),
        },
        Ok(_) => fallback_xmp(
            g,
            "source XMP plus GPano exceeds one JPEG APP1 segment; wrote GPano-only XMP".into(),
        ),
        Err(error) => fallback_xmp(
            g,
            format!("source XMP could not be parsed or merged ({error}); wrote GPano-only XMP"),
        ),
    }
}

fn fallback_xmp(g: &GpanoFields, warning: String) -> XmpBuild {
    XmpBuild {
        packet: gpano_xmp(g),
        warnings: vec![warning],
    }
}

fn merge_source_xmp(text: &str, g: &GpanoFields) -> std::result::Result<String, String> {
    register_namespace(GPANO_NAMESPACE, "GPano").map_err(|error| error.to_string())?;
    let mut meta = XmpMeta::parse(text).map_err(|error| error.to_string())?;
    let stale: Vec<String> = meta
        .all_properties()
        .into_iter()
        .filter(|property| property.namespace_uri == GPANO_NAMESPACE)
        .map(|property| property.name)
        .collect();
    for name in stale {
        meta.delete_property(GPANO_NAMESPACE, &name)
            .map_err(|error| error.to_string())?;
    }
    set_gpano_properties(&mut meta, g)?;
    update_descriptive_properties(&mut meta, g)?;
    let packet = meta.serialize_packet().map_err(|error| error.to_string())?;
    Ok(normalize_serialized_xmp(packet))
}

/// xmpkit 0.1.6 writes nested RDF structures as
/// `<rdf:Description rdf:parseType="Resource">`. `rdf:parseType` is only valid
/// on a property element, not on a node element, so Adobe XMPCore rejects the
/// whole packet (Aves then sees no GPano metadata). Remove that attribute while
/// keeping the nested description form, which is valid RDF/XML.
fn normalize_serialized_xmp(packet: String) -> String {
    packet
        .replace(
            "<rdf:Description rdf:parseType=\"Resource\">",
            "<rdf:Description>",
        )
        .replace(
            "<rdf:Description rdf:parseType=\"Resource\"/>",
            "<rdf:Description/>",
        )
}

fn set_gpano_properties(
    meta: &mut XmpMeta,
    g: &GpanoFields,
) -> std::result::Result<(), String> {
    let values = [
        ("ProjectionType", g.projection_type.to_string()),
        (
            "UsePanoramaViewer",
            if g.use_panorama_viewer { "True" } else { "False" }.to_string(),
        ),
        (
            "FullPanoWidthPixels",
            g.full_pano_width_pixels.to_string(),
        ),
        (
            "FullPanoHeightPixels",
            g.full_pano_height_pixels.to_string(),
        ),
        (
            "CroppedAreaImageWidthPixels",
            g.cropped_area_image_width_pixels.to_string(),
        ),
        (
            "CroppedAreaImageHeightPixels",
            g.cropped_area_image_height_pixels.to_string(),
        ),
        (
            "CroppedAreaLeftPixels",
            g.cropped_area_left_pixels.to_string(),
        ),
        (
            "CroppedAreaTopPixels",
            g.cropped_area_top_pixels.to_string(),
        ),
    ];
    for (name, value) in values {
        meta.set_property(
            GPANO_NAMESPACE,
            name,
            XmpValue::String(value),
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// XMP often duplicates raster facts. If the source carried these properties,
/// replace them with values for the cropped sRGB output instead of preserving
/// stale source dimensions or orientation.
fn update_descriptive_properties(
    meta: &mut XmpMeta,
    g: &GpanoFields,
) -> std::result::Result<(), String> {
    let width = i64::from(g.cropped_area_image_width_pixels);
    let height = i64::from(g.cropped_area_image_height_pixels);
    let updates = [
        (xmpkit::ns::TIFF, "ImageWidth", width),
        (xmpkit::ns::TIFF, "ImageLength", height),
        (xmpkit::ns::TIFF, "Orientation", 1),
        (xmpkit::ns::EXIF, "PixelXDimension", width),
        (xmpkit::ns::EXIF, "PixelYDimension", height),
    ];
    for (namespace, name, value) in updates {
        if meta.has_property(namespace, name) {
            meta.set_property(namespace, name, XmpValue::Integer(value))
                .map_err(|error| error.to_string())?;
        }
    }
    if meta.has_property(xmpkit::ns::DC, "format") {
        meta.set_property(
            xmpkit::ns::DC,
            "format",
            XmpValue::String("image/jpeg".into()),
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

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

    #[test]
    fn source_xmp_survives_and_stale_gpano_is_replaced() {
        let g = TemplateProfile::template_v0().gpano_fields();
        let source = concat!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "  <rdf:Description rdf:about=\"\" xmlns:GPano=\"http://ns.google.com/photos/1.0/panorama/\"\n",
            "    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n",
            "    xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\"\n",
            "    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n",
            "    xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n",
            "    GPano:ProjectionType=\"stale\" xmp:CreatorTool=\"SourceTool\"\n",
            "    dc:format=\"image/tiff\"\n",
            "    tiff:ImageWidth=\"8256\" tiff:ImageLength=\"6192\" tiff:Orientation=\"6\"\n",
            "    exif:PixelXDimension=\"8256\" exif:PixelYDimension=\"6192\" />\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
            "<?xpacket end=\"w\"?>"
        );
        let build = output_xmp(Some(source.as_bytes()), &g);
        assert!(build.warnings.is_empty());
        assert!(!build.packet.contains("stale"));
        let meta = XmpMeta::parse(&build.packet).unwrap();
        assert_eq!(
            meta.get_property(GPANO_NAMESPACE, "ProjectionType")
                .unwrap().as_str(),
            Some("equirectangular")
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::XMP, "CreatorTool")
                .unwrap().as_str(),
            Some("SourceTool")
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::TIFF, "ImageWidth")
                .unwrap().as_int(),
            Some(7833)
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::TIFF, "ImageLength")
                .unwrap().as_int(),
            Some(6216)
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::TIFF, "Orientation")
                .unwrap().as_int(),
            Some(1)
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::EXIF, "PixelXDimension")
                .unwrap().as_int(),
            Some(7833)
        );
        assert_eq!(
            meta.get_property(xmpkit::ns::DC, "format")
                .unwrap().as_str(),
            Some("image/jpeg")
        );
    }

    #[test]
    fn nested_description_parse_type_is_removed() {
        let packet = "<rdf:Description rdf:parseType=\"Resource\"><xmp:CreatorTool>A</xmp:CreatorTool></rdf:Description>";
        assert_eq!(
            normalize_serialized_xmp(packet.into()),
            "<rdf:Description><xmp:CreatorTool>A</xmp:CreatorTool></rdf:Description>"
        );
    }

    #[test]
    fn nested_source_structs_are_adobe_xmpcore_compatible() {
        let g = TemplateProfile::template_v0().gpano_fields();
        let source = concat!(
            "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"\n",
            "   xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\">\n",
            "  <rdf:Description rdf:about=\"\">\n",
            "   <crs:Look rdf:parseType=\"Resource\">\n",
            "    <crs:Name>Adobe Color</crs:Name>\n",
            "   </crs:Look>\n",
            "  </rdf:Description>\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
            "<?xpacket end=\"w\"?>"
        );
        let raw = XmpMeta::parse(source).unwrap().serialize_packet().unwrap();
        assert!(raw.contains("<rdf:Description rdf:parseType=\"Resource\">"));
        let build = output_xmp(Some(source.as_bytes()), &g);
        assert!(build.warnings.is_empty());
        assert!(!build.packet.contains("<rdf:Description rdf:parseType=\"Resource\">"));
        assert!(build.packet.contains("crs:Name"));
        XmpMeta::parse(&build.packet).unwrap();
    }

    #[test]
    fn malformed_source_xmp_falls_back_with_a_warning() {
        let g = TemplateProfile::template_v0().gpano_fields();
        let build = output_xmp(Some(b"not xmp"), &g);
        assert_eq!(build.warnings.len(), 1);
        assert!(build.packet.contains("GPano:ProjectionType=\"equirectangular\""));
    }
}

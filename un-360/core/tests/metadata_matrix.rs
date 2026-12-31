use un360_core::gpano::{parse_gpano_xml, GPANO_NAMESPACE};
use un360_core::metadata::{
    normalize_exif_orientation, rewrite_jpeg_metadata, strip_gpano_from_xmp,
};
use un360_core::{
    decode_preview_rgba, export_jpeg, probe_jpeg, rgb8_to_srgb8, Aspect, GeometryError,
    PanoGeometry, SourceError, View,
};
use lcms2::{CIExyY, CIExyYTRIPLE, ToneCurve};

fn encode_plain(width: u16, height: u16) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut rgb = Vec::with_capacity(pixels * 3);
    for _ in 0..pixels {
        rgb.extend_from_slice(&[120, 140, 160]);
    }
    let mut bytes = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut bytes, 90);
    encoder
        .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .expect("encode plain JPEG");
    bytes
}

fn encode_solid_with_icc(
    width: u16,
    height: u16,
    pixel: [u8; 3],
    icc: &[u8],
) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut rgb = Vec::with_capacity(pixels * 3);
    for _ in 0..pixels {
        rgb.extend_from_slice(&pixel);
    }
    let mut bytes = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut bytes, 95);
    encoder
        .add_icc_profile(icc)
        .expect("embed the synthetic Adobe RGB ICC profile");
    encoder
        .encode(&rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .expect("encode JPEG with ICC");
    bytes
}

fn synthetic_adobe_rgb_icc() -> Vec<u8> {
    let white = CIExyY {
        x: 0.3127,
        y: 0.3290,
        Y: 1.0,
    };
    let primaries = CIExyYTRIPLE {
        Red: CIExyY {
            x: 0.6400,
            y: 0.3300,
            Y: 1.0,
        },
        Green: CIExyY {
            x: 0.2100,
            y: 0.7100,
            Y: 1.0,
        },
        Blue: CIExyY {
            x: 0.1500,
            y: 0.0600,
            Y: 1.0,
        },
    };
    let curve = ToneCurve::new(2.199_218_75);
    let profile = lcms2::Profile::new_rgb(&white, &primaries, &[&curve, &curve, &curve])
        .expect("create synthetic Adobe RGB profile");
    profile
        .icc()
        .expect("serialise synthetic Adobe RGB profile")
}

fn center_rgb(preview: &un360_core::PreviewImage) -> [u8; 3] {
    let x = preview.width as usize / 2;
    let y = preview.height as usize / 2;
    let index = (y * preview.width as usize + x) * 4;
    [
        preview.rgba[index],
        preview.rgba[index + 1],
        preview.rgba[index + 2],
    ]
}

fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0xFF);
    out.push(marker);
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn insert_after_soi(jpeg: &[u8], segments: &[Vec<u8>]) -> Vec<u8> {
    let mut output = Vec::new();
    output.extend_from_slice(&jpeg[..2]);
    for segment in segments {
        output.extend_from_slice(segment);
    }
    output.extend_from_slice(&jpeg[2..]);
    output
}

fn xmp_segment(xmp: &str) -> Vec<u8> {
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(xmp.as_bytes());
    segment(0xE1, &payload)
}

fn gpano_xmp(width: u32, height: u32) -> String {
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:GPano=\"{GPANO_NAMESPACE}\">\
         <GPano:ProjectionType>equirectangular</GPano:ProjectionType>\
         <GPano:FullPanoWidthPixels>{width}</GPano:FullPanoWidthPixels>\
         <GPano:FullPanoHeightPixels>{height}</GPano:FullPanoHeightPixels>\
         <GPano:CroppedAreaImageWidthPixels>{width}</GPano:CroppedAreaImageWidthPixels>\
         <GPano:CroppedAreaImageHeightPixels>{height}</GPano:CroppedAreaImageHeightPixels>\
         <GPano:CroppedAreaLeftPixels>0</GPano:CroppedAreaLeftPixels>\
         <GPano:CroppedAreaTopPixels>0</GPano:CroppedAreaTopPixels>\
        </rdf:Description></rdf:RDF></x:xmpmeta>"
    )
}

fn strip_app_segments(jpeg: &[u8]) -> Vec<u8> {
    assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    let mut output = vec![0xFF, 0xD8];
    let mut position = 2usize;
    while position + 1 < jpeg.len() {
        let marker_start = position;
        if jpeg[position] != 0xFF {
            break;
        }
        while position < jpeg.len() && jpeg[position] == 0xFF {
            position += 1;
        }
        let marker = jpeg[position];
        position += 1;
        if marker == 0xDA {
            output.extend_from_slice(&jpeg[marker_start..]);
            return output;
        }
        if marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            break;
        }
        let length = u16::from_be_bytes([jpeg[position], jpeg[position + 1]]) as usize;
        let end = position + length;
        if !(0xE0..=0xEF).contains(&marker) {
            output.extend_from_slice(&jpeg[marker_start..end]);
        }
        position = end;
    }
    output
}

#[test]
fn metadata_less_and_gpano_less_sources_are_cleanly_rejected() {
    let plain = encode_plain(64, 32);
    let no_app = strip_app_segments(&plain);
    let probe = probe_jpeg(&no_app).expect("a JPEG without APP segments still parses");
    assert!(probe.xmp.is_none());
    assert!(probe.icc_profile.is_none());
    assert_eq!(probe.exif_orientation, None);
    let error = PanoGeometry::from_jpeg(&no_app).expect_err("no GPano geometry should be rejected");
    assert!(matches!(
        error,
        SourceError::Geometry(GeometryError::NoGpano(_))
    ));

    let xmp = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description><dc:title xmlns:dc=\"http://purl.org/dc/elements/1.1/\">No panorama here</dc:title></rdf:Description></rdf:RDF></x:xmpmeta>";
    let with_ordinary_xmp = insert_after_soi(&plain, &[xmp_segment(xmp)]);
    let probe = probe_jpeg(&with_ordinary_xmp).expect("ordinary XMP parses");
    assert!(probe.xmp.is_some());
    let error = PanoGeometry::from_jpeg(&with_ordinary_xmp)
        .expect_err("XMP without GPano geometry should be rejected");
    assert!(matches!(
        error,
        SourceError::Geometry(GeometryError::NoGpano(_))
    ));
}

#[test]
fn gpano_without_icc_or_exif_uses_the_srgb_fallback_end_to_end() {
    let width = 320u16;
    let height = 160u16;
    let plain = encode_plain(width, height);
    let with_gpano = insert_after_soi(
        &plain,
        &[xmp_segment(&gpano_xmp(width as u32, height as u32))],
    );
    let probe = probe_jpeg(&with_gpano).expect("GPano JPEG parses");
    assert!(probe.icc_profile.is_none());
    assert_eq!(probe.exif_orientation, None);
    let geometry = PanoGeometry::from_jpeg(&with_gpano).expect("valid GPano geometry");
    assert_eq!(geometry.exif_orientation, 1);
    assert_eq!(geometry.crop_w, width as f64);
    assert!(geometry.covers_full_sphere());

    let preview = decode_preview_rgba(&with_gpano, geometry.exif_orientation, 64)
        .expect("preview with sRGB fallback");
    assert_eq!((preview.width, preview.height), (64, 32));

    let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
    let plan = geometry.plan_output(&view).expect("native output plan");
    let exported = export_jpeg(&geometry, &view, &with_gpano).expect("export with sRGB fallback");
    let output = probe_jpeg(&exported).expect("exported JPEG parses");
    assert_eq!(output.width, plan.width);
    assert_eq!(output.height, plan.height);
    assert!(output.icc_profile.is_some());
    let xmp = output.xmp.expect("XMP not replaced by a non-XMP packet");
    assert!(!xmp.contains("GPano"));
    assert!(!xmp.contains(GPANO_NAMESPACE));
}

#[test]
fn embedded_adobe_rgb_profile_is_applied_in_preview_and_export() {
    let width = 320u16;
    let height = 160u16;
    let source_pixel = [200u8, 60, 30];
    let icc = synthetic_adobe_rgb_icc();
    let plain = encode_solid_with_icc(width, height, source_pixel, &icc);
    let with_gpano = insert_after_soi(
        &plain,
        &[xmp_segment(&gpano_xmp(width as u32, height as u32))],
    );
    let probe = probe_jpeg(&with_gpano).expect("Adobe RGB GPano JPEG parses");
    assert_eq!(probe.icc_profile.as_deref(), Some(icc.as_slice()));
    let geometry = PanoGeometry::from_jpeg(&with_gpano).expect("valid GPano geometry");
    let expected = rgb8_to_srgb8(&source_pixel, Some(&icc)).expect("sRGB conversion");
    let untagged = rgb8_to_srgb8(&source_pixel, None).expect("untagged sRGB fallback");
    assert_ne!(expected, untagged, "the synthetic Adobe RGB profile must change colour");

    let preview = decode_preview_rgba(&with_gpano, geometry.exif_orientation, 64)
        .expect("preview with embedded Adobe RGB");
    assert_eq!((preview.width, preview.height), (64, 32));
    let preview_rgb = center_rgb(&preview);
    for channel in 0..3 {
        assert!(
            (preview_rgb[channel] as i16 - expected[channel] as i16).abs() <= 6,
            "preview channel {channel}: {preview_rgb:?} vs {expected:?}"
        );
    }

    let view = View::from_euler(0.0, 0.0, 0.0, 90.0_f64.to_radians(), Aspect::R16x9);
    let exported = export_jpeg(&geometry, &view, &with_gpano).expect("colour-managed export");
    let output_probe = probe_jpeg(&exported).expect("exported JPEG parses");
    let output_icc = output_probe.icc_profile.expect("sRGB output profile");
    assert_ne!(output_icc, icc, "the source profile must not be copied to the output");
    let output_preview = decode_preview_rgba(&exported, 1, 64)
        .expect("preview of exported sRGB JPEG");
    let exported_rgb = center_rgb(&output_preview);
    for channel in 0..3 {
        assert!(
            (exported_rgb[channel] as i16 - expected[channel] as i16).abs() <= 8,
            "export channel {channel}: {exported_rgb:?} vs {expected:?}"
        );
    }
}

#[test]
fn truncated_and_corrupted_jpegs_are_handled_without_panicking() {
    let jpeg = encode_plain(96, 48);
    let mut cases = Vec::new();
    for cut in (0..jpeg.len()).step_by(23) {
        cases.push(jpeg[..cut].to_vec());
    }
    cases.push(jpeg.clone());
    for index in [
        0usize,
        1,
        2,
        3,
        7,
        jpeg.len() / 3,
        jpeg.len() / 2,
        jpeg.len().saturating_sub(2),
    ] {
        let mut corrupted = jpeg.clone();
        corrupted[index] ^= 0x5A;
        cases.push(corrupted);
    }
    for case in cases {
        let _ = probe_jpeg(&case);
        let _ = decode_preview_rgba(&case, 1, 64);
    }
}

#[test]
fn malformed_xmp_and_metadata_segment_lengths_are_handled_without_panicking() {
    let plain = encode_plain(64, 32);
    let xmp = gpano_xmp(64, 32);
    let with_gpano = insert_after_soi(&plain, &[xmp_segment(&xmp)]);
    for (cut, _) in xmp.char_indices().step_by(29) {
        let _ = strip_gpano_from_xmp(&xmp[..cut]);
    }
    let malformed = vec![
        String::new(),
        "<".to_string(),
        "<x:xmpmeta".to_string(),
        format!("<x:xmpmeta xmlns:GPano=\"{GPANO_NAMESPACE}\">"),
        format!("<x:xmpmeta xmlns:GPano=\"{GPANO_NAMESPACE}\"><rdf:RDF></rdf:RDF>"),
    ];
    for bad in malformed {
        let _ = strip_gpano_from_xmp(&bad);
    }
    let encoded = encode_plain(32, 16);
    let _ = rewrite_jpeg_metadata(&with_gpano, &encoded);
    for length in [0u16, 1, 2, 0xFFFF] {
        let mut broken = with_gpano.clone();
        broken[4..6].copy_from_slice(&length.to_be_bytes());
        let _ = probe_jpeg(&broken);
        let _ = PanoGeometry::from_jpeg(&broken);
        let _ = rewrite_jpeg_metadata(&broken, &encoded);
    }
}

fn exif_orientation_payload(orientation: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x0112u16.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_le_bytes());
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    payload
}

#[test]
fn malformed_exif_orientation_is_handled_without_panicking() {
    let payload = exif_orientation_payload(6);
    let normalized = normalize_exif_orientation(&payload).expect("valid EXIF");
    assert_eq!(&normalized[normalized.len() - 8..normalized.len() - 6], &[1, 0]);

    for cut in 0..payload.len() {
        let _ = normalize_exif_orientation(&payload[..cut]);
    }
    for index in 0..payload.len() {
        let mut mutated = payload.clone();
        mutated[index] ^= 0xFF;
        let _ = normalize_exif_orientation(&mutated);
    }
    let tiff_start = 6;
    for offset in [0u32, 1, 2, 4, payload.len() as u32, u32::MAX] {
        let mut mutated = payload.clone();
        mutated[tiff_start + 4..tiff_start + 8].copy_from_slice(&offset.to_le_bytes());
        let _ = normalize_exif_orientation(&mutated);
    }
    for count in [0u16, 1, 0xFFFF] {
        let mut mutated = payload.clone();
        mutated[tiff_start + 8..tiff_start + 10].copy_from_slice(&count.to_le_bytes());
        let _ = normalize_exif_orientation(&mutated);
    }
}

#[test]
fn deep_and_wide_xmp_packets_are_handled_without_panicking() {
    let mut deep = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" xmlns:GPano=\"{GPANO_NAMESPACE}\">"
    );
    for _ in 0..1500 {
        deep.push_str("<x:a>");
    }
    deep.push_str("<x:b/>");
    for _ in 0..1500 {
        deep.push_str("</x:a>");
    }
    deep.push_str("</x:xmpmeta>");
    let _ = strip_gpano_from_xmp(&deep);
    assert!(parse_gpano_xml(&deep, 64, 32, 1).is_err());

    let mut wide = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" xmlns:GPano=\"{GPANO_NAMESPACE}\">"
    );
    for _ in 0..2000 {
        wide.push_str("<x:a/>");
    }
    wide.push_str("</x:xmpmeta>");
    let _ = strip_gpano_from_xmp(&wide);
}

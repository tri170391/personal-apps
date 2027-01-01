//! JPEG output: 8-bit sRGB, quality 95, 4:4:4, optimised Huffman, with an
//! embedded sRGB ICC profile and GPano XMP.

use mozjpeg::{ColorSpace, Compress, Marker};

use crate::error::{CoreError, Result};
use crate::render::Rgb8Image;
use crate::xmp::XMP_APP1_PREFIX;

const ICC_PREFIX: &[u8; 12] = b"ICC_PROFILE\0";
const EXIF_PREFIX: &[u8; 6] = b"Exif\0\0";
const PHOTOSHOP_HEADER: &[u8; 14] = b"Photoshop 3.0\0";
const MAX_ICC_CHUNK_DATA: usize = 65_533 - 14;
const MAX_SEGMENT_PAYLOAD: usize = 65_533;

#[derive(Debug, Clone, Copy, Default)]
pub struct JpegMetadata<'a> {
    /// Bare TIFF/Exif block, without the `Exif\0\0` prefix.
    pub exif: Option<&'a [u8]>,
    /// Raw IPTC-NAA bytes, wrapped in a Photoshop APP13 resource.
    pub iptc: Option<&'a [u8]>,
}

/// Encode an sRGB8 raster. The caller supplies the already-serialised sRGB
/// profile and XMP packet.
pub fn encode_jpeg_gpano(
    image: &Rgb8Image,
    srgb_icc: &[u8],
    xmp: &str,
    quality: f32,
) -> Result<Vec<u8>> {
    encode_jpeg_with_metadata(image, srgb_icc, xmp, JpegMetadata::default(), quality)
}

/// Encode an sRGB8 raster with optional Exif and IPTC metadata.
pub fn encode_jpeg_with_metadata(
    image: &Rgb8Image,
    srgb_icc: &[u8],
    xmp: &str,
    metadata: JpegMetadata<'_>,
    quality: f32,
) -> Result<Vec<u8>> {
    let width = u16::try_from(image.width).map_err(|_| CoreError::Jpeg("width exceeds JPEG limit".into()))?;
    let height = u16::try_from(image.height).map_err(|_| CoreError::Jpeg("height exceeds JPEG limit".into()))?;
    if image.pixels.len() != width as usize * height as usize {
        return Err(CoreError::Jpeg("pixel buffer length does not match dimensions".into()));
    }

    let mut rgb = Vec::with_capacity(image.pixels.len() * 3);
    for p in &image.pixels {
        rgb.extend_from_slice(p);
    }

    let mut encoder = Compress::new(ColorSpace::JCS_RGB);
    encoder.set_size(width as usize, height as usize);
    encoder.set_quality(quality);
    encoder.set_chroma_sampling_pixel_sizes((1, 1), (1, 1));
    encoder.set_optimize_coding(true);
    let mut started = encoder
        .start_compress(Vec::new())
        .map_err(|e| CoreError::Jpeg(e.to_string()))?;

    if let Some(exif) = metadata.exif {
        write_exif(&mut started, exif)?;
    }
    write_icc(&mut started, srgb_icc)?;
    write_xmp(&mut started, xmp)?;
    if let Some(iptc) = metadata.iptc {
        write_iptc(&mut started, iptc)?;
    }
    started
        .write_scanlines(&rgb)
        .map_err(|e| CoreError::Jpeg(e.to_string()))?;
    started.finish().map_err(|e| CoreError::Jpeg(e.to_string()))
}

fn write_icc(started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>, icc: &[u8]) -> Result<()> {
    if icc.is_empty() {
        return Err(CoreError::Jpeg("sRGB ICC profile is empty".into()));
    }
    let chunks: Vec<&[u8]> = icc.chunks(MAX_ICC_CHUNK_DATA).collect();
    if chunks.len() > 255 {
        return Err(CoreError::Jpeg("ICC profile requires more than 255 JPEG chunks".into()));
    }
    for (index, chunk) in chunks.iter().enumerate() {
        let mut payload = Vec::with_capacity(14 + chunk.len());
        payload.extend_from_slice(ICC_PREFIX);
        payload.push(index as u8 + 1);
        payload.push(chunks.len() as u8);
        payload.extend_from_slice(chunk);
        started.write_marker(Marker::APP(2), &payload);
    }
    Ok(())
}

fn write_exif(
    started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>,
    exif: &[u8],
) -> Result<()> {
    let mut payload = Vec::with_capacity(EXIF_PREFIX.len() + exif.len());
    payload.extend_from_slice(EXIF_PREFIX);
    payload.extend_from_slice(exif);
    if payload.len() > MAX_SEGMENT_PAYLOAD {
        return Err(CoreError::Jpeg(
            "Exif block exceeds one JPEG APP1 segment".into(),
        ));
    }
    started.write_marker(Marker::APP(1), &payload);
    Ok(())
}

fn write_iptc(
    started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>,
    iptc: &[u8],
) -> Result<()> {
    // Adobe Photoshop image resource: signature, IPTC-NAA id, an empty Pascal
    // name padded to even, then a big-endian length and the IIM payload.
    let mut payload = Vec::with_capacity(PHOTOSHOP_HEADER.len() + 14 + iptc.len());
    payload.extend_from_slice(PHOTOSHOP_HEADER);
    payload.extend_from_slice(b"8BIM");
    payload.extend_from_slice(&0x0404u16.to_be_bytes());
    payload.extend_from_slice(&[0, 0]);
    let len = u32::try_from(iptc.len())
        .map_err(|_| CoreError::Jpeg("IPTC block is too large".into()))?;
    payload.extend_from_slice(&len.to_be_bytes());
    payload.extend_from_slice(iptc);
    if iptc.len() % 2 == 1 {
        payload.push(0);
    }
    if payload.len() > MAX_SEGMENT_PAYLOAD {
        return Err(CoreError::Jpeg(
            "IPTC block exceeds one JPEG APP13 segment".into(),
        ));
    }
    started.write_marker(Marker::APP(13), &payload);
    Ok(())
}

fn write_xmp(started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>, xmp: &str) -> Result<()> {
    let mut payload = Vec::with_capacity(XMP_APP1_PREFIX.len() + xmp.len());
    payload.extend_from_slice(XMP_APP1_PREFIX);
    payload.extend_from_slice(xmp.as_bytes());
    if payload.len() > MAX_SEGMENT_PAYLOAD {
        return Err(CoreError::Jpeg("XMP packet exceeds one JPEG APP1 segment".into()));
    }
    started.write_marker(Marker::APP(1), &payload);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::srgb_icc_profile;
    use crate::profile::TemplateProfile;
    use crate::xmp::gpano_xmp;

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn encodes_a_jpeg_with_icc_and_gpano_xmp() {
        let image = Rgb8Image {
            width: 2,
            height: 2,
            pixels: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        };
        let icc = srgb_icc_profile().unwrap();
        let xmp = gpano_xmp(&TemplateProfile::template_v0().gpano_fields());
        let bytes = encode_jpeg_gpano(&image, &icc, &xmp, 95.0).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        assert!(contains(&bytes, ICC_PREFIX));
        assert!(contains(&bytes, b"http://ns.adobe.com/xap/1.0/"));
        assert!(contains(&bytes, b"GPano:ProjectionType=\"equirectangular\""));
    }

    #[test]
    fn wraps_iptc_in_a_photoshop_app13_segment() {
        let image = Rgb8Image {
            width: 2,
            height: 2,
            pixels: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        };
        let icc = srgb_icc_profile().unwrap();
        let xmp = gpano_xmp(&TemplateProfile::template_v0().gpano_fields());
        let iptc = b"\x1c\x02\x05\x00\x05Title";
        let metadata = JpegMetadata {
            exif: None,
            iptc: Some(iptc),
        };
        let bytes = encode_jpeg_with_metadata(&image, &icc, &xmp, metadata, 95.0).unwrap();
        assert!(contains(&bytes, PHOTOSHOP_HEADER));
        assert!(contains(&bytes, b"8BIM\x04\x04\x00\x00"));
        assert!(contains(&bytes, iptc));
    }
}

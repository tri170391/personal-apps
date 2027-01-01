//! JPEG output: 8-bit sRGB, quality 95, 4:4:4, optimised Huffman, with an
//! embedded sRGB ICC profile and GPano XMP.

use mozjpeg::{ColorSpace, Compress, Marker};

use crate::error::{CoreError, Result};
use crate::render::Rgb8Image;
use crate::xmp::XMP_APP1_PREFIX;

const ICC_PREFIX: &[u8; 12] = b"ICC_PROFILE\0";
const MAX_ICC_CHUNK_DATA: usize = 65_533 - 14;
const MAX_APP1_PAYLOAD: usize = 65_533;

/// Encode an sRGB8 raster. The caller supplies the already-serialised sRGB
/// profile and GPano XMP packet.
pub fn encode_jpeg_gpano(
    image: &Rgb8Image,
    srgb_icc: &[u8],
    xmp: &str,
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

    write_icc(&mut started, srgb_icc)?;
    write_xmp(&mut started, xmp)?;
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

fn write_xmp(started: &mut mozjpeg::compress::CompressStarted<Vec<u8>>, xmp: &str) -> Result<()> {
    let mut payload = Vec::with_capacity(XMP_APP1_PREFIX.len() + xmp.len());
    payload.extend_from_slice(XMP_APP1_PREFIX);
    payload.extend_from_slice(xmp.as_bytes());
    if payload.len() > MAX_APP1_PAYLOAD {
        return Err(CoreError::Jpeg("GPano XMP packet exceeds one JPEG APP1 segment".into()));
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
}

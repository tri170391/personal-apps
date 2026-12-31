use thiserror::Error;

const SOI: u8 = 0xD8;
const SOS: u8 = 0xDA;
const EOI: u8 = 0xD9;
const APP1: u8 = 0xE1;
const APP2: u8 = 0xE2;
const SOF0: u8 = 0xC0;
const SOF2: u8 = 0xC2;

const XMP_APP1_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const EXIF_APP1_HEADER: &[u8] = b"Exif\0\0";
const ICC_APP2_HEADER: &[u8] = b"ICC_PROFILE\0";

/// Errors while reading the JPEG container. All of these reject the source.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum JpegError {
    #[error("not a JPEG file")]
    NotJpeg,
    #[error("truncated JPEG")]
    Truncated,
    #[error("malformed JPEG: {0}")]
    Malformed(String),
    #[error("unsupported JPEG: {0}")]
    Unsupported(String),
}

/// Header-only view of a JPEG source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JpegProbe {
    pub width: u32,
    pub height: u32,
    pub oriented_width: u32,
    pub oriented_height: u32,
    pub components: u8,
    pub precision: u8,
    pub progressive: bool,
    pub exif_orientation: Option<u16>,
    pub xmp: Option<String>,
    pub icc_profile: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy)]
struct SofInfo {
    width: u32,
    height: u32,
    components: u8,
    precision: u8,
    progressive: bool,
}

fn be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

/// Parse the JPEG marker stream up to the first scan, collecting XMP, EXIF
/// orientation, and the frame header. Pixel data is not touched.
pub fn probe_jpeg(bytes: &[u8]) -> Result<JpegProbe, JpegError> {
    if bytes.len() < 2 || bytes[0] != 0xFF || bytes[1] != SOI {
        return Err(JpegError::NotJpeg);
    }

    let mut pos = 2usize;
    let mut sof: Option<SofInfo> = None;
    let mut exif_orientation: Option<u16> = None;
    let mut xmp: Option<String> = None;
    let mut icc_chunks: Vec<Option<Vec<u8>>> = Vec::new();
    let mut icc_chunk_count: Option<usize> = None;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return Err(JpegError::Malformed("expected a marker".into()));
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(JpegError::Truncated);
        }
        let marker = bytes[pos];
        pos += 1;

        if marker == SOS {
            break;
        }
        if marker == EOI {
            break;
        }
        if marker == 0x00 {
            return Err(JpegError::Malformed("invalid marker 0x00".into()));
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }

        let segment_len = be_u16(bytes, pos).ok_or(JpegError::Truncated)? as usize;
        if segment_len < 2 {
            return Err(JpegError::Malformed("segment shorter than its length field".into()));
        }
        let payload_start = pos + 2;
        let next = pos.checked_add(segment_len).ok_or(JpegError::Truncated)?;
        if next > bytes.len() {
            return Err(JpegError::Truncated);
        }
        let payload = &bytes[payload_start..next];

        match marker {
            APP1 => {
                if let Some(xmp_payload) = payload.strip_prefix(XMP_APP1_HEADER) {
                    if xmp.is_none() {
                        let end = xmp_payload
                            .iter()
                            .position(|byte| *byte == 0)
                            .unwrap_or(xmp_payload.len());
                        xmp = Some(String::from_utf8_lossy(&xmp_payload[..end]).into_owned());
                    }
                } else if payload.starts_with(EXIF_APP1_HEADER) && exif_orientation.is_none() {
                    exif_orientation = parse_exif_orientation(payload);
                }
            }
            APP2 => {
                if let Some(icc_payload) = payload.strip_prefix(ICC_APP2_HEADER) {
                    if icc_payload.len() < 2 {
                        return Err(JpegError::Malformed("short ICC profile chunk".into()));
                    }
                    let sequence = icc_payload[0] as usize;
                    let count = icc_payload[1] as usize;
                    if count == 0 || sequence == 0 || sequence > count {
                        return Err(JpegError::Malformed("invalid ICC profile chunk indices".into()));
                    }
                    match icc_chunk_count {
                        Some(existing) if existing != count => {
                            return Err(JpegError::Malformed("inconsistent ICC profile chunk count".into()));
                        }
                        None => {
                            icc_chunk_count = Some(count);
                            icc_chunks.resize(count, None);
                        }
                        _ => {}
                    }
                    if icc_chunks[sequence - 1].is_some() {
                        return Err(JpegError::Malformed("duplicate ICC profile chunk".into()));
                    }
                    icc_chunks[sequence - 1] = Some(icc_payload[2..].to_vec());
                }
            }
            SOF0 | SOF2 => {
                if sof.is_none() {
                    sof = Some(parse_sof(marker, payload)?);
                }
            }
            0xC1 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF => {
                return Err(JpegError::Unsupported(format!(
                    "SOF marker 0x{marker:02X} is not baseline/progressive"
                )));
            }
            _ => {}
        }

        pos = next;
    }

    let sof = sof.ok_or_else(|| JpegError::Malformed("missing frame header".into()))?;
    let swap_axes = matches!(exif_orientation, Some(5..=8));
    let (oriented_width, oriented_height) = if swap_axes {
        (sof.height, sof.width)
    } else {
        (sof.width, sof.height)
    };
    let icc_profile = if icc_chunks.is_empty() {
        None
    } else {
        let mut profile = Vec::new();
        for (index, chunk) in icc_chunks.into_iter().enumerate() {
            let chunk = chunk.ok_or_else(|| {
                JpegError::Malformed(format!("missing ICC profile chunk {}", index + 1))
            })?;
            profile.extend_from_slice(&chunk);
        }
        Some(profile)
    };

    Ok(JpegProbe {
        width: sof.width,
        height: sof.height,
        oriented_width,
        oriented_height,
        components: sof.components,
        precision: sof.precision,
        progressive: sof.progressive,
        exif_orientation,
        xmp,
        icc_profile,
    })
}

fn parse_sof(marker: u8, payload: &[u8]) -> Result<SofInfo, JpegError> {
    if payload.len() < 6 {
        return Err(JpegError::Malformed("short frame header".into()));
    }
    let precision = payload[0];
    let height = be_u16(payload, 1).ok_or(JpegError::Truncated)? as u32;
    let width = be_u16(payload, 3).ok_or(JpegError::Truncated)? as u32;
    let components = payload[5];

    if precision != 8 {
        return Err(JpegError::Unsupported(format!(
            "{precision}-bit samples are not supported"
        )));
    }
    if components != 1 && components != 3 {
        return Err(JpegError::Unsupported(format!(
            "{components}-component JPEG is not supported"
        )));
    }
    if width == 0 || height == 0 {
        return Err(JpegError::Malformed("zero image dimension".into()));
    }

    Ok(SofInfo {
        width,
        height,
        components,
        precision,
        progressive: marker == SOF2,
    })
}

fn parse_exif_orientation(payload: &[u8]) -> Option<u16> {
    let tiff = payload.strip_prefix(EXIF_APP1_HEADER)?;
    if tiff.len() < 8 {
        return None;
    }
    let little = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |offset: usize| -> Option<u16> {
        let raw = tiff.get(offset..offset + 2)?;
        if little {
            Some(u16::from_le_bytes([raw[0], raw[1]]))
        } else {
            Some(u16::from_be_bytes([raw[0], raw[1]]))
        }
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        let raw = tiff.get(offset..offset + 4)?;
        if little {
            Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
        } else {
            Some(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
        }
    };

    if read_u16(2)? != 42 {
        return None;
    }
    let ifd0_offset = read_u32(4)? as usize;
    let entry_count = read_u16(ifd0_offset)? as usize;
    for index in 0..entry_count {
        let entry = ifd0_offset.checked_add(2 + index.checked_mul(12)?)?;
        let tag = read_u16(entry)?;
        if tag != 0x0112 {
            continue;
        }
        let value_type = read_u16(entry + 2)?;
        let count = read_u32(entry + 4)?;
        if value_type == 3 && count == 1 {
            return read_u16(entry + 8);
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
        out.push(0xFF);
        out.push(marker);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
    }

    fn fake_jpeg(marker: u8, width: u16, height: u16, xmp: Option<&str>) -> Vec<u8> {
        let mut bytes = vec![0xFF, SOI];
        if let Some(xml) = xmp {
            let mut payload = XMP_APP1_HEADER.to_vec();
            payload.extend_from_slice(xml.as_bytes());
            push_segment(&mut bytes, APP1, &payload);
        }
        let mut sof = vec![8, (height >> 8) as u8, height as u8, (width >> 8) as u8, width as u8, 3];
        sof.extend_from_slice(&[1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
        push_segment(&mut bytes, marker, &sof);
        bytes.extend_from_slice(&[0xFF, SOS, 0x00, 0x02]);
        bytes
    }

    #[test]
    fn probe_reads_frame_and_xmp_without_scanning_entropy() {
        let bytes = fake_jpeg(SOF0, 8000, 4000, Some("<x:xmpmeta/>"));
        let probe = probe_jpeg(&bytes).expect("probe");
        assert_eq!(probe.width, 8000);
        assert_eq!(probe.height, 4000);
        assert_eq!(probe.oriented_width, 8000);
        assert_eq!(probe.components, 3);
        assert!(!probe.progressive);
        assert_eq!(probe.xmp.as_deref(), Some("<x:xmpmeta/>"));
    }

    #[test]
    fn probe_marks_progressive() {
        let probe = probe_jpeg(&fake_jpeg(SOF2, 100, 50, None)).expect("probe");
        assert!(probe.progressive);
        assert_eq!(probe.oriented_width, 100);
    }

    #[test]
    fn probe_rejects_12_bit() {
        let mut bytes = fake_jpeg(SOF0, 100, 50, None);
        // Find the SOF payload's precision byte: FF C0 00 11 08 ...
        let index = bytes
            .windows(3)
            .position(|window| window == [0xFF, SOF0, 0x00])
            .unwrap()
            + 4;
        bytes[index] = 12;
        assert!(matches!(probe_jpeg(&bytes), Err(JpegError::Unsupported(_))));
    }

    #[test]
    fn exif_orientation_swaps_dimensions() {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut payload = EXIF_APP1_HEADER.to_vec();
        payload.extend_from_slice(&tiff);
        let mut bytes = vec![0xFF, SOI];
        push_segment(&mut bytes, APP1, &payload);
        push_segment(&mut bytes, SOF0, &[8, 0, 64, 0, 120, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
        bytes.extend_from_slice(&[0xFF, SOS, 0x00, 0x02]);
        let probe = probe_jpeg(&bytes).expect("probe");
        assert_eq!(probe.width, 120);
        assert_eq!(probe.height, 64);
        assert_eq!(probe.exif_orientation, Some(6));
        assert_eq!(probe.oriented_width, 64);
        assert_eq!(probe.oriented_height, 120);
    }
}

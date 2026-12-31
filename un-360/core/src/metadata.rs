use std::ops::Range;

use roxmltree::Document;
use thiserror::Error;

use crate::gpano::GPANO_NAMESPACE;

const EXIF_PREFIX: &[u8] = b"Exif\0\0";
const XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_EXTENSION_PREFIX: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const ICC_PREFIX: &[u8] = b"ICC_PROFILE\0";
const COM_MARKER: u8 = 0xFE;

#[derive(Debug, Error)]
pub enum MetadataError {
    #[error("not a JPEG file")]
    NotJpeg,
    #[error("truncated JPEG metadata")]
    Truncated,
    #[error("malformed JPEG metadata: {0}")]
    MalformedJpeg(String),
    #[error("JPEG metadata segment is too large")]
    SegmentTooLarge,
    #[error("XMP metadata is not valid UTF-8")]
    InvalidUtf8,
    #[error("XMP XML is malformed: {0}")]
    InvalidXml(String),
    #[error("GPano metadata could not be removed from XMP")]
    GpanoRemains,
    #[error("EXIF metadata is malformed: {0}")]
    MalformedExif(String),
}

fn read_u16(bytes: &[u8], offset: usize, little: bool) -> Option<u16> {
    let raw = bytes.get(offset..offset + 2)?;
    Some(if little {
        u16::from_le_bytes([raw[0], raw[1]])
    } else {
        u16::from_be_bytes([raw[0], raw[1]])
    })
}

fn read_u32(bytes: &[u8], offset: usize, little: bool) -> Option<u32> {
    let raw = bytes.get(offset..offset + 4)?;
    Some(if little {
        u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])
    } else {
        u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]])
    })
}

fn write_u16(bytes: &mut [u8], offset: usize, little: bool, value: u16) {
    let raw = if little {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    };
    bytes[offset..offset + 2].copy_from_slice(&raw);
}

fn write_u32(bytes: &mut [u8], offset: usize, little: bool, value: u32) {
    let raw = if little {
        value.to_le_bytes()
    } else {
        value.to_be_bytes()
    };
    bytes[offset..offset + 4].copy_from_slice(&raw);
}

fn contains_gpano_bytes(bytes: &[u8]) -> bool {
    bytes
        .windows(GPANO_NAMESPACE.len())
        .any(|window| window == GPANO_NAMESPACE.as_bytes())
        || bytes.windows(6).any(|window| window == b"GPano:")
}

fn namespace_declaration_ranges(xml: &str) -> Vec<Range<usize>> {
    let bytes = xml.as_bytes();
    let mut ranges = Vec::new();
    let mut search = 0usize;
    while search + 5 <= bytes.len() {
        let Some(relative) = xml[search..].find("xmlns") else {
            break;
        };
        let start = search + relative;
        let after = start + 5;
        let previous_ok = start == 0
            || bytes[start - 1].is_ascii_whitespace()
            || bytes[start - 1] == b'<';
        let next_ok = after >= bytes.len()
            || bytes[after] == b':'
            || bytes[after] == b'='
            || bytes[after].is_ascii_whitespace();
        if previous_ok && next_ok {
            let mut cursor = after;
            if cursor < bytes.len() && bytes[cursor] == b':' {
                cursor += 1;
                while cursor < bytes.len()
                    && !bytes[cursor].is_ascii_whitespace()
                    && bytes[cursor] != b'='
                {
                    cursor += 1;
                }
            }
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'=' {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if cursor < bytes.len() && (bytes[cursor] == b'\'' || bytes[cursor] == b'"') {
                    let quote = bytes[cursor];
                    let value_start = cursor + 1;
                    if let Some(end_relative) = bytes[value_start..].iter().position(|byte| *byte == quote) {
                        let value_end = value_start + end_relative;
                        if &xml[value_start..value_end] == GPANO_NAMESPACE {
                            let mut remove_start = start;
                            while remove_start > 0 && bytes[remove_start - 1].is_ascii_whitespace() {
                                remove_start -= 1;
                            }
                            ranges.push(remove_start..value_end + 1);
                        }
                    }
                }
            }
        }
        search = after;
    }
    ranges
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.start < last.end {
                if range.end > last.end {
                    last.end = range.end;
                }
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

fn parse_xml(xml: &str) -> Result<Document<'_>, MetadataError> {
    crate::xml_guard::check_depth(xml)
        .map_err(|error| MetadataError::InvalidXml(error.to_owned()))?;
    Document::parse(xml).map_err(|error| MetadataError::InvalidXml(error.to_string()))
}

fn document_uses_gpano_namespace(xml: &str) -> Result<bool, MetadataError> {
    let doc = parse_xml(xml)?;
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        if node.tag_name().namespace() == Some(GPANO_NAMESPACE) {
            return Ok(true);
        }
        if node.namespaces().any(|namespace| namespace.uri() == GPANO_NAMESPACE) {
            return Ok(true);
        }
        if node
            .attributes()
            .any(|attribute| attribute.namespace() == Some(GPANO_NAMESPACE))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Remove every GPano-namespace element, attribute and namespace declaration
/// from an XMP packet. Ordinary XMP properties are retained byte-for-byte.
pub fn strip_gpano_from_xmp(xml: &str) -> Result<String, MetadataError> {
    if !xml.contains(GPANO_NAMESPACE) {
        return Ok(xml.to_owned());
    }
    let doc = parse_xml(xml)?;
    let mut ranges = Vec::new();
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let parent_is_gpano = node
            .parent()
            .map(|parent| parent.is_element() && parent.tag_name().namespace() == Some(GPANO_NAMESPACE))
            .unwrap_or(false);
        if node.tag_name().namespace() == Some(GPANO_NAMESPACE) {
            if !parent_is_gpano {
                ranges.push(node.range());
            }
            continue;
        }
        for attribute in node.attributes() {
            if attribute.namespace() == Some(GPANO_NAMESPACE) {
                ranges.push(attribute.range());
            }
        }
    }
    ranges.extend(namespace_declaration_ranges(xml));
    let mut edited = xml.to_owned();
    for range in merge_ranges(ranges).into_iter().rev() {
        edited.replace_range(range, "");
    }
    if document_uses_gpano_namespace(&edited)? || edited.contains(GPANO_NAMESPACE) {
        return Err(MetadataError::GpanoRemains);
    }
    Ok(edited)
}

/// Set the EXIF Orientation tag in an APP1 Exif payload to 1. Other EXIF
/// bytes are retained. The export pixels are upright, so orientation must
/// not ask viewers to rotate them again.
pub fn normalize_exif_orientation(payload: &[u8]) -> Result<Vec<u8>, MetadataError> {
    let Some(tiff) = payload.strip_prefix(EXIF_PREFIX) else {
        return Ok(payload.to_vec());
    };
    if tiff.len() < 8 {
        return Err(MetadataError::MalformedExif("short TIFF header".into()));
    }
    let little = match &tiff[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err(MetadataError::MalformedExif("unknown TIFF byte order".into())),
    };
    if read_u16(tiff, 2, little) != Some(42) {
        return Err(MetadataError::MalformedExif("bad TIFF magic".into()));
    }
    let ifd0 = read_u32(tiff, 4, little).ok_or_else(|| {
        MetadataError::MalformedExif("missing IFD0 offset".into())
    })? as usize;
    let count = read_u16(tiff, ifd0, little)
        .ok_or_else(|| MetadataError::MalformedExif("missing IFD0 entry count".into()))?
        as usize;
    let entries_start = ifd0
        .checked_add(2)
        .ok_or_else(|| MetadataError::MalformedExif("IFD0 offset overflow".into()))?;
    let entries_end = entries_start
        .checked_add(count.checked_mul(12).ok_or_else(|| {
            MetadataError::MalformedExif("IFD0 entry count overflow".into())
        })?)
        .ok_or_else(|| MetadataError::MalformedExif("IFD0 extent overflow".into()))?;
    if entries_end > tiff.len() {
        return Err(MetadataError::MalformedExif("IFD0 extends beyond EXIF data".into()));
    }
    let mut result = payload.to_vec();
    for index in 0..count {
        let entry = entries_start + index * 12;
        if read_u16(tiff, entry, little) != Some(0x0112) {
            continue;
        }
        let tag_type = read_u16(tiff, entry + 2, little)
            .ok_or_else(|| MetadataError::MalformedExif("missing Orientation type".into()))?;
        let value_count = read_u32(tiff, entry + 4, little)
            .ok_or_else(|| MetadataError::MalformedExif("missing Orientation count".into()))?;
        if value_count == 0 {
            return Err(MetadataError::MalformedExif("zero Orientation count".into()));
        }
        let value_size = match tag_type {
            1 => 1usize,
            3 => 2,
            4 => 4,
            other => {
                return Err(MetadataError::MalformedExif(format!(
                    "unsupported Orientation type {other}"
                )));
            }
        };
        let total = value_size
            .checked_mul(value_count as usize)
            .ok_or_else(|| MetadataError::MalformedExif("Orientation size overflow".into()))?;
        let tiff_offset = if total <= 4 {
            entry + 8
        } else {
            read_u32(tiff, entry + 8, little)
                .ok_or_else(|| MetadataError::MalformedExif("missing Orientation offset".into()))?
                as usize
        };
        if tiff_offset
            .checked_add(value_size)
            .map_or(true, |end| end > tiff.len())
        {
            return Err(MetadataError::MalformedExif("Orientation value outside EXIF data".into()));
        }
        let payload_offset = EXIF_PREFIX.len() + tiff_offset;
        match value_size {
            1 => result[payload_offset] = 1,
            2 => write_u16(&mut result, payload_offset, little, 1),
            4 => write_u32(&mut result, payload_offset, little, 1),
            _ => unreachable!(),
        }
        return Ok(result);
    }
    Ok(result)
}

fn append_segment(output: &mut Vec<u8>, marker: u8, payload: &[u8]) -> Result<(), MetadataError> {
    let length = payload.len() + 2;
    if length > u16::MAX as usize {
        return Err(MetadataError::SegmentTooLarge);
    }
    output.push(0xFF);
    output.push(marker);
    output.extend_from_slice(&(length as u16).to_be_bytes());
    output.extend_from_slice(payload);
    Ok(())
}

fn trim_trailing_nuls(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    &bytes[..end]
}

fn read_metadata_segments<'a>(jpeg: &'a [u8]) -> Result<(Vec<(u8, &'a [u8])>, bool), MetadataError> {
    if jpeg.len() < 2 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return Err(MetadataError::NotJpeg);
    }
    let mut pos = 2usize;
    let mut segments = Vec::new();
    let mut has_gpano_extension = false;
    while pos < jpeg.len() {
        if jpeg[pos] != 0xFF {
            return Err(MetadataError::MalformedJpeg("expected a marker".into()));
        }
        while pos < jpeg.len() && jpeg[pos] == 0xFF {
            pos += 1;
        }
        if pos >= jpeg.len() {
            return Err(MetadataError::Truncated);
        }
        let marker = jpeg[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let length = read_u16(jpeg, pos, false).ok_or(MetadataError::Truncated)? as usize;
        if length < 2 {
            return Err(MetadataError::MalformedJpeg("segment shorter than its length field".into()));
        }
        let payload_start = pos + 2;
        let next = pos.checked_add(length).ok_or(MetadataError::Truncated)?;
        if next > jpeg.len() {
            return Err(MetadataError::Truncated);
        }
        let payload = &jpeg[payload_start..next];
        if (0xE0..=0xEF).contains(&marker) || marker == COM_MARKER {
            if marker == 0xE1
                && payload.starts_with(XMP_EXTENSION_PREFIX)
                && contains_gpano_bytes(payload)
            {
                has_gpano_extension = true;
            }
            segments.push((marker, payload));
        }
        pos = next;
    }
    Ok((segments, has_gpano_extension))
}

/// Build the final flat JPEG: the new encoded pixel stream plus the source
/// metadata, minus GPano, source ICC, and stale JFIF/Adobe segments. The
/// encoded JPEG already carries its own sRGB ICC profile.
pub fn rewrite_jpeg_metadata(source_jpeg: &[u8], encoded_jpeg: &[u8]) -> Result<Vec<u8>, MetadataError> {
    if encoded_jpeg.len() < 2 || encoded_jpeg[0] != 0xFF || encoded_jpeg[1] != 0xD8 {
        return Err(MetadataError::MalformedJpeg("encoded JPEG has no SOI".into()));
    }
    let (segments, has_gpano_extension) = read_metadata_segments(source_jpeg)?;
    let mut output = Vec::with_capacity(encoded_jpeg.len() + 4096);
    output.extend_from_slice(&encoded_jpeg[..2]);
    for (marker, payload) in segments {
        match marker {
            0xE0 | 0xEE => continue,
            0xE1 => {
                if payload.starts_with(EXIF_PREFIX) {
                    let patched = normalize_exif_orientation(payload)?;
                    append_segment(&mut output, marker, &patched)?;
                } else if payload.starts_with(XMP_PREFIX) {
                    let xmp_bytes = trim_trailing_nuls(&payload[XMP_PREFIX.len()..]);
                    let xmp = std::str::from_utf8(xmp_bytes).map_err(|_| MetadataError::InvalidUtf8)?;
                    let stripped = strip_gpano_from_xmp(xmp)?;
                    let mut segment = Vec::with_capacity(XMP_PREFIX.len() + stripped.len());
                    segment.extend_from_slice(XMP_PREFIX);
                    segment.extend_from_slice(stripped.as_bytes());
                    append_segment(&mut output, marker, &segment)?;
                } else if payload.starts_with(XMP_EXTENSION_PREFIX) {
                    if !has_gpano_extension {
                        append_segment(&mut output, marker, payload)?;
                    }
                } else {
                    append_segment(&mut output, marker, payload)?;
                }
            }
            0xE2 => {
                if payload.starts_with(ICC_PREFIX) {
                    continue;
                }
                append_segment(&mut output, marker, payload)?;
            }
            COM_MARKER => append_segment(&mut output, marker, payload)?,
            _ => {
                append_segment(&mut output, marker, payload)?;
            }
        }
    }
    output.extend_from_slice(&encoded_jpeg[2..]);
    let (segments, _) = read_metadata_segments(&output)?;
    for (marker, payload) in segments {
        if marker == 0xE1
            && (payload.starts_with(XMP_PREFIX) || payload.starts_with(XMP_EXTENSION_PREFIX))
            && contains_gpano_bytes(payload)
        {
            return Err(MetadataError::GpanoRemains);
        }
    }
    Ok(output)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageio::encode_jpeg_v1;
    use crate::jpeg::probe_jpeg;
    use crate::resample::LinearImage;

    fn test_xmp() -> &'static str {
        r##"<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?>
<x:xmpmeta xmlns:x='adobe:ns:meta/'>
 <rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>
  <rdf:Description rdf:about=''
   xmlns:dc='http://purl.org/dc/elements/1.1/'
   xmlns:GPano='http://ns.google.com/photos/1.0/panorama/'
   dc:format='image/jpeg'
   GPano:ProjectionType='equirectangular'>
   <dc:title><rdf:Alt><rdf:li xml:lang='x-default'>Keep this title</rdf:li></rdf:Alt></dc:title>
   <GPano:FullPanoWidthPixels>17758</GPano:FullPanoWidthPixels>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end='w'?>"##
    }

    fn push_u16(bytes: &mut Vec<u8>, little: bool, value: u16) {
        bytes.extend_from_slice(&if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }

    fn push_u32(bytes: &mut Vec<u8>, little: bool, value: u32) {
        bytes.extend_from_slice(&if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }

    fn exif_payload(little: bool, orientation: u16) -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(if little { b"II" } else { b"MM" });
        push_u16(&mut tiff, little, 42);
        push_u32(&mut tiff, little, 8);
        push_u16(&mut tiff, little, 1);
        push_u16(&mut tiff, little, 0x0112);
        push_u16(&mut tiff, little, 3);
        push_u32(&mut tiff, little, 1);
        push_u16(&mut tiff, little, orientation);
        tiff.extend_from_slice(&[0, 0]);
        push_u32(&mut tiff, little, 0);
        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        payload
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

    #[test]
    fn xmp_with_gpano_is_stripped_without_losing_other_properties() {
        let xmp = test_xmp();
        let stripped = strip_gpano_from_xmp(xmp).unwrap();
        assert!(stripped.contains("Keep this title"));
        assert!(stripped.contains("dc:title"));
        assert!(!stripped.contains("GPano"));
        assert!(!stripped.contains("FullPanoWidthPixels"));
        assert!(!stripped.contains("ProjectionType"));
        roxmltree::Document::parse(&stripped).expect("stripped XMP must remain valid XML");
    }

    #[test]
    fn metadata_free_xmp_is_unchanged() {
        let xmp = "<x:xmpmeta xmlns:x='adobe:ns:meta/'/>";
        assert_eq!(strip_gpano_from_xmp(xmp).unwrap(), xmp);
    }

    #[test]
    fn exif_orientation_is_normalised_in_both_byte_orders() {
        for little in [true, false] {
            let source = exif_payload(little, 6);
            let patched = normalize_exif_orientation(&source).unwrap();
            let expected: [u8; 2] = if little { 1u16.to_le_bytes() } else { 1u16.to_be_bytes() };
            assert_eq!(&patched[24..26], &expected);
        }
    }

    #[test]
    fn final_jpeg_keeps_ordinary_metadata_and_drops_gpano() {
        let mut image = LinearImage::new(2, 1);
        image.pixels[0] = [0.2, 0.4, 0.6];
        image.pixels[1] = [0.1, 0.2, 0.3];
        let base = encode_jpeg_v1(&image).unwrap();

        let mut xmp_payload = XMP_PREFIX.to_vec();
        xmp_payload.extend_from_slice(test_xmp().as_bytes());
        let exif_payload = exif_payload(true, 6);
        let iptc = b"Photoshop 3.0\0iptc-test";
        let comment = b"kept comment";
        let source = insert_after_soi(
            &base,
            &[
                segment(0xE1, &xmp_payload),
                segment(0xE1, &exif_payload),
                segment(0xED, iptc),
                segment(0xFE, comment),
            ],
        );

        let rewritten = rewrite_jpeg_metadata(&source, &base).unwrap();
        let probe = probe_jpeg(&rewritten).unwrap();
        assert_eq!(probe.exif_orientation, Some(1));
        let xmp = probe.xmp.expect("XMP retained");
        assert!(xmp.contains("Keep this title"));
        assert!(!xmp.contains("GPano"));
        assert!(probe.icc_profile.is_some());
        assert!(rewritten.windows(iptc.len()).any(|window| window == iptc));
        assert!(rewritten.windows(comment.len()).any(|window| window == comment));
        assert!(!rewritten
            .windows(GPANO_NAMESPACE.len())
            .any(|window| window == GPANO_NAMESPACE.as_bytes()));
    }
}

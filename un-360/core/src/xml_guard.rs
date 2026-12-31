//! Conservative nesting guard for untrusted XMP packets.
//!
//! roxmltree 0.20 has an entity-reference depth limit but no element-depth
//! limit. A 64 KB XMP packet can still contain enough nested elements to
//! overflow the stack, which aborts the process rather than yielding a parse
//! error. Reject such packets before handing them to the XML parser.

/// Maximum element nesting accepted in an XMP packet. Real XMP packets are
/// shallow; this is far below the depth that can overflow a test/worker stack.
pub(crate) const MAX_XML_DEPTH: usize = 256;

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    let mut index = start;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
        } else {
            match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'>' => return Some(index),
                _ => {}
            }
        }
        index += 1;
    }
    None
}

/// Return an error for malformed or excessively nested XML. Valid XMP is
/// unaffected. This only scans markup to bound nesting; roxmltree still
/// performs the actual well-formedness parse.
pub(crate) fn check_depth(xml: &str) -> Result<(), &'static str> {
    let bytes = xml.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let rest = &bytes[index..];
        if rest.starts_with(b"<!--") {
            let end = find_bytes(&rest[4..], b"-->").ok_or("unterminated XML comment")?;
            index += 4 + end + 3;
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            let end = find_bytes(&rest[9..], b"]]>").ok_or("unterminated CDATA section")?;
            index += 9 + end + 3;
            continue;
        }
        if rest.starts_with(b"<?") {
            let end = find_bytes(&rest[2..], b"?>").ok_or("unterminated processing instruction")?;
            index += 2 + end + 2;
            continue;
        }
        if rest.starts_with(b"<!") {
            return Err("XML declarations and DTDs are not supported");
        }
        if rest.starts_with(b"</") {
            if depth == 0 {
                return Err("unbalanced XML end tag");
            }
            depth -= 1;
            index = tag_end(bytes, index + 2).ok_or("unterminated XML end tag")? + 1;
            continue;
        }
        depth += 1;
        if depth > MAX_XML_DEPTH {
            return Err("XMP XML is nested too deeply");
        }
        let end = tag_end(bytes, index + 1).ok_or("unterminated XML start tag")?;
        let mut back = end;
        while back > index + 1 && bytes[back - 1].is_ascii_whitespace() {
            back -= 1;
        }
        if back > index + 1 && bytes[back - 1] == b'/' {
            depth -= 1;
        }
        index = end + 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_depth;

    #[test]
    fn shallow_markup_and_markup_like_text_are_accepted() {
        assert!(check_depth("<a><b x='> </a>'>text</b><c/></a>").is_ok());
        assert!(check_depth("<a><!-- <ignored> --><![CDATA[<ignored>]]></a>").is_ok());
        assert!(check_depth("<a><?pi <ignored> ?></a>").is_ok());
    }

    #[test]
    fn excessive_nesting_is_rejected() {
        let mut deep = String::new();
        for _ in 0..=super::MAX_XML_DEPTH {
            deep.push_str("<a>");
        }
        assert!(check_depth(&deep).is_err());
    }
}

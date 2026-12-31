use un360_core::{decode_preview_rgba, probe_jpeg};

/// Upright, capped-resolution sRGB preview pixels for the GPU editor.
#[derive(Debug, Clone)]
pub struct PreviewTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub error: Option<String>,
}

/// Decode the source for preview only. The full-resolution export path
/// decodes again; this call never touches the source file.
pub fn load_preview(path: String, max_edge: u32) -> PreviewTexture {
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => return PreviewTexture::error(format!("cannot read source: {error}")),
    };
    let orientation = match probe_jpeg(&bytes) {
        Ok(probe) => probe.exif_orientation.unwrap_or(1),
        Err(error) => return PreviewTexture::error(error.to_string()),
    };
    match decode_preview_rgba(&bytes, orientation, max_edge) {
        Ok(preview) => PreviewTexture {
            width: preview.width,
            height: preview.height,
            rgba: preview.rgba,
            error: None,
        },
        Err(error) => PreviewTexture::error(error.to_string()),
    }
}

impl PreviewTexture {
    fn error(message: impl Into<String>) -> Self {
        Self {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            error: Some(message.into()),
        }
    }
}

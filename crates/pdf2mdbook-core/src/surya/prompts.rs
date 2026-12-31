//! Exact training-time prompt contract for `datalab-to/surya-ocr-2.5`.
//! Do not paraphrase without retraining.

pub const LAYOUT_PROMPT: &str = "Output the layout of this image as JSON. Each entry is a dict with \"label\", \"bbox\", and \"count\" fields. Bbox is x0 y0 x1 y1, normalized 0-1000.";

pub const BLOCK_PROMPT: &str = "OCR this block image to HTML.";

pub const HIGH_ACCURACY_BBOX_PROMPT: &str = "OCR this image to HTML. Each block is a div with data-label and data-bbox (x0 y0 x1 y1, normalized 0-1000).";

pub const SURYA_MODEL_ALIAS: &str = "datalab-to/surya-ocr-2.5";

/// Labels that should be cropped from the page image as embedded assets.
pub fn is_image_label(label: &str) -> bool {
    matches!(
        label,
        "Picture" | "Image" | "Diagram" | "Figure" | "PictureGroup" | "FigureGroup"
    )
}

/// Normalize Surya data-label names to Marker chunks `block_type` names.
pub fn normalize_block_type(label: &str) -> String {
    match label {
        "Section-Header" | "Title" => "SectionHeader".to_string(),
        "Page-Header" => "PageHeader".to_string(),
        "Page-Footer" => "PageFooter".to_string(),
        "List-Group" => "ListGroup".to_string(),
        "Table-Of-Contents" => "TableOfContents".to_string(),
        "Equation-Block" => "Equation".to_string(),
        "Image" => "Picture".to_string(),
        "Table-Group" => "TableGroup".to_string(),
        "Picture-Group" => "PictureGroup".to_string(),
        "Figure-Group" => "FigureGroup".to_string(),
        other => other.replace('-', ""),
    }
}

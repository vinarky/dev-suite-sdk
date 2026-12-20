pub mod document;
pub mod synctex;

pub use document::{apply_color_mode_rgba, PdfDocument, PdfEngine, PdfError};
pub use synctex::{SyncTexIndex, SyncTexLocation, SyncTexTarget};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PdfColorMode {
    #[default]
    Normal,
    Inverted,
    Sepia,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfRect {
    pub x_pt: f32,
    pub y_pt: f32,
    pub width_pt: f32,
    pub height_pt: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PdfLinkTarget {
    InternalPage {
        page: usize,
        x_pt: Option<f32>,
        y_pt: Option<f32>,
    },
    ExternalUri(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfLinkAnnotation {
    pub rect: PdfRect,
    pub target: PdfLinkTarget,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfOutlineItem {
    pub title: String,
    pub page: Option<usize>,
    pub level: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfSearchMatch {
    pub page: usize,
    pub rects: Vec<PdfRect>,
}

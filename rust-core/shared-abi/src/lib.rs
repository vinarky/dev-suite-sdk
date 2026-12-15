use core::ffi::c_void;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub type NativeHandle = *mut c_void;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuiteEvent {
    RunCommand(String),
    SendSelection(String),
    SyncWorkingDir(String),
    OpenLocation {
        path: String,
        line: usize,
        col: usize,
    },
    NotifyFileChanged(String),
}

#[derive(Debug, Default, Clone)]
pub struct SuiteEventBus {
    queue: Arc<Mutex<VecDeque<SuiteEvent>>>,
}

impl SuiteEventBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, event: SuiteEvent) {
        let mut guard = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.push_back(event);
    }

    pub fn drain(&self) -> Vec<SuiteEvent> {
        let mut guard = self
            .queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.drain(..).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_normalized_f32(self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledSpan {
    pub start_byte: usize,
    pub end_byte: usize,
    pub color: RgbaColor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderLine {
    pub line_number: usize,
    pub text: String,
    pub spans: Vec<StyledSpan>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderFrame {
    pub lines: Vec<RenderLine>,
    pub total_lines: usize,
    pub first_visible_line: usize,
    pub cursor_line: Option<usize>,
    pub cursor_byte_in_line: usize,
    pub selection: Option<(usize, usize, usize, usize)>,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub line_height: f32,
    pub font_size: f32,
    pub gutter_width: f32,
    pub background: RgbaColor,
    pub gutter_background: RgbaColor,
    pub gutter_text: RgbaColor,
    pub default_text: RgbaColor,
    pub cursor_color: RgbaColor,
    pub selection_color: RgbaColor,
}

impl Default for RenderFrame {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            total_lines: 1,
            first_visible_line: 0,
            cursor_line: Some(0),
            cursor_byte_in_line: 0,
            selection: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            line_height: 44.0,
            font_size: 32.0,
            gutter_width: 96.0,
            background: RgbaColor::new(30, 34, 42, 255),
            gutter_background: RgbaColor::new(24, 28, 35, 255),
            gutter_text: RgbaColor::new(110, 118, 134, 255),
            default_text: RgbaColor::new(220, 223, 228, 255),
            cursor_color: RgbaColor::new(97, 175, 239, 255),
            selection_color: RgbaColor::new(62, 68, 81, 180),
        }
    }
}

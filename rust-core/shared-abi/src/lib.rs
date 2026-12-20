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
pub struct DiagnosticSpan {
    pub line: usize,
    pub start_col_byte: usize,
    pub end_col_byte: usize,
    pub is_error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldIndicator {
    pub line: usize,
    pub is_folded: bool,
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
    pub indent_width: usize,
    pub show_indent_guides: bool,
    pub soft_wrap: bool,
    pub diagnostics: Vec<DiagnosticSpan>,
    pub folds: Vec<FoldIndicator>,
    pub matching_brackets: Vec<(usize, usize)>,
    pub search_highlights: Vec<(usize, usize, usize)>,
    pub content_y_offset: Option<f32>,
    pub background: RgbaColor,
    pub gutter_background: RgbaColor,
    pub gutter_text: RgbaColor,
    pub default_text: RgbaColor,
    pub cursor_color: RgbaColor,
    pub selection_color: RgbaColor,
    pub active_line_color: RgbaColor,
}

impl Default for RenderFrame {
    fn default() -> Self {
        let theme = SuiteTheme::one_dark();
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
            indent_width: 2,
            show_indent_guides: true,
            soft_wrap: false,
            diagnostics: Vec::new(),
            folds: Vec::new(),
            matching_brackets: Vec::new(),
            search_highlights: Vec::new(),
            content_y_offset: None,
            background: theme.background,
            gutter_background: theme.gutter_background,
            gutter_text: theme.gutter_text,
            default_text: theme.foreground,
            cursor_color: theme.cursor,
            selection_color: theme.selection,
            active_line_color: theme.active_line_bg,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuiteTheme {
    pub background: RgbaColor,
    pub gutter_background: RgbaColor,
    pub gutter_text: RgbaColor,
    pub foreground: RgbaColor,
    pub cursor: RgbaColor,
    pub selection: RgbaColor,
    pub active_line_bg: RgbaColor,
    pub keyword: RgbaColor,
    pub string: RgbaColor,
    pub number: RgbaColor,
    pub constant: RgbaColor,
    pub comment: RgbaColor,
    pub function: RgbaColor,
    pub type_name: RgbaColor,
    pub operator: RgbaColor,
}

impl SuiteTheme {
    pub const fn one_dark() -> Self {
        Self {
            background: RgbaColor::new(30, 34, 42, 255),
            gutter_background: RgbaColor::new(24, 28, 35, 255),
            gutter_text: RgbaColor::new(110, 118, 134, 255),
            foreground: RgbaColor::new(220, 223, 228, 255),
            cursor: RgbaColor::new(97, 175, 239, 255),
            selection: RgbaColor::new(62, 68, 81, 180),
            active_line_bg: RgbaColor::new(40, 44, 54, 255),
            keyword: RgbaColor::new(198, 120, 221, 255),
            string: RgbaColor::new(152, 195, 121, 255),
            number: RgbaColor::new(209, 154, 102, 255),
            constant: RgbaColor::new(224, 108, 117, 255),
            comment: RgbaColor::new(127, 132, 142, 255),
            function: RgbaColor::new(97, 175, 239, 255),
            type_name: RgbaColor::new(229, 192, 123, 255),
            operator: RgbaColor::new(86, 182, 194, 255),
        }
    }

    pub const fn one_light() -> Self {
        Self {
            background: RgbaColor::new(250, 250, 250, 255),
            gutter_background: RgbaColor::new(250, 250, 250, 255),
            gutter_text: RgbaColor::new(110, 119, 129, 255),
            foreground: RgbaColor::new(36, 41, 47, 255),
            cursor: RgbaColor::new(0, 105, 92, 255),
            selection: RgbaColor::new(0, 105, 92, 72),
            active_line_bg: RgbaColor::new(0, 0, 0, 12),
            keyword: RgbaColor::new(207, 34, 46, 255),
            string: RgbaColor::new(10, 48, 105, 255),
            number: RgbaColor::new(5, 80, 174, 255),
            constant: RgbaColor::new(5, 80, 174, 255),
            comment: RgbaColor::new(110, 119, 129, 255),
            function: RgbaColor::new(130, 80, 223, 255),
            type_name: RgbaColor::new(17, 99, 41, 255),
            operator: RgbaColor::new(149, 56, 0, 255),
        }
    }

    pub const fn nord() -> Self {
        Self {
            background: RgbaColor::new(46, 52, 64, 255),
            gutter_background: RgbaColor::new(41, 46, 57, 255),
            gutter_text: RgbaColor::new(97, 110, 136, 255),
            foreground: RgbaColor::new(216, 222, 233, 255),
            cursor: RgbaColor::new(136, 192, 208, 255),
            selection: RgbaColor::new(67, 76, 94, 190),
            active_line_bg: RgbaColor::new(59, 66, 82, 255),
            keyword: RgbaColor::new(129, 161, 193, 255),
            string: RgbaColor::new(163, 190, 140, 255),
            number: RgbaColor::new(180, 142, 173, 255),
            constant: RgbaColor::new(191, 97, 106, 255),
            comment: RgbaColor::new(97, 110, 136, 255),
            function: RgbaColor::new(136, 192, 208, 255),
            type_name: RgbaColor::new(235, 203, 139, 255),
            operator: RgbaColor::new(143, 188, 187, 255),
        }
    }

    pub fn from_json_str(json: &str) -> Option<Self> {
        let mut theme = Self::one_dark();
        let mut parsed_any = false;
        for raw_line in json.lines() {
            let line = raw_line.trim().trim_end_matches(',');
            let Some((raw_k, raw_v)) = line.split_once(':') else {
                continue;
            };
            let key = raw_k.trim().trim_matches('"');
            let val = raw_v.trim().trim_matches('"');
            let Some(color) = parse_hex_color(val) else {
                continue;
            };
            parsed_any = true;
            match key {
                "background" => theme.background = color,
                "gutter_background" => theme.gutter_background = color,
                "gutter_text" => theme.gutter_text = color,
                "foreground" => theme.foreground = color,
                "cursor" => theme.cursor = color,
                "selection" => theme.selection = color,
                "active_line_bg" => theme.active_line_bg = color,
                "keyword" => theme.keyword = color,
                "string" => theme.string = color,
                "number" => theme.number = color,
                "constant" => theme.constant = color,
                "comment" => theme.comment = color,
                "function" => theme.function = color,
                "type_name" => theme.type_name = color,
                "operator" => theme.operator = color,
                _ => {}
            }
        }
        if parsed_any {
            Some(theme)
        } else {
            None
        }
    }
}

fn parse_hex_color(hex: &str) -> Option<RgbaColor> {
    let hex = hex.strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(RgbaColor::new(r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(RgbaColor::new(r, g, b, a))
        }
        _ => None,
    }
}

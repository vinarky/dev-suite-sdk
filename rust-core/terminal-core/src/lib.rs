use shared_abi::{RenderFrame, RenderLine, RgbaColor, StyledSpan, SuiteEvent, SuiteEventBus, SuiteTheme};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use vte::{Params, Parser, Perform};

const DEFAULT_FG: RgbaColor = RgbaColor::new(220, 223, 228, 255);
const DEFAULT_BG: RgbaColor = RgbaColor::new(22, 25, 31, 255);
const MAX_SCROLLBACK: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCell {
    pub ch: char,
    pub fg: RgbaColor,
    pub bg: RgbaColor,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
        }
    }
}

pub struct TerminalEmulator {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<TerminalCell>>,
    alt_saved_grid: Option<Vec<Vec<TerminalCell>>>,
    alt_saved_cursor: (usize, usize),
    in_alt_screen: bool,
    scrollback: VecDeque<Vec<TerminalCell>>,
    cursor_row: usize,
    cursor_col: usize,
    current_fg: RgbaColor,
    current_bg: RgbaColor,
    theme: SuiteTheme,
    active_hyperlink: Option<String>,
    hyperlinks: HashMap<(usize, usize), String>,
    parser: Parser,
}

impl TerminalEmulator {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let theme = SuiteTheme::one_dark();
        Self {
            cols,
            rows,
            grid: vec![vec![TerminalCell::default(); cols]; rows],
            alt_saved_grid: None,
            alt_saved_cursor: (0, 0),
            in_alt_screen: false,
            scrollback: VecDeque::new(),
            cursor_row: 0,
            cursor_col: 0,
            current_fg: DEFAULT_FG,
            current_bg: DEFAULT_BG,
            theme,
            active_hyperlink: None,
            hyperlinks: HashMap::new(),
            parser: Parser::new(),
        }
    }

    pub fn set_theme(&mut self, theme: SuiteTheme) {
        self.theme = theme;
    }

    pub fn hyperlink_at(&self, visible_row: usize, col: usize) -> Option<&str> {
        let abs_line = self.scrollback.len() + visible_row;
        self.hyperlinks.get(&(abs_line, col)).map(String::as_str)
    }

    pub fn search_scrollback(&self, query: &str) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        for (idx, row) in self
            .scrollback
            .iter()
            .chain(self.grid.iter())
            .enumerate()
        {
            let (text, _) = row_cells_to_string(row);
            for (byte_pos, _) in text.match_indices(query) {
                let col = text[..byte_pos].chars().count();
                results.push((idx, col));
            }
        }
        results
    }

    pub fn extract_text(
        &self,
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
    ) -> String {
        let (sr, sc, er, ec) = if (start_row, start_col) <= (end_row, end_col) {
            (start_row, start_col, end_row, end_col)
        } else {
            (end_row, end_col, start_row, start_col)
        };
        let mut out = Vec::new();
        for row_idx in sr..=er {
            let Some(row) = self.grid.get(row_idx) else {
                continue;
            };
            let from = if row_idx == sr { sc } else { 0 }.min(row.len());
            let to = if row_idx == er {
                ec.saturating_add(1)
            } else {
                row.len()
            }
            .min(row.len());
            let slice: String = row[from..to].iter().map(|c| c.ch).collect();
            out.push(slice.trim_end().to_owned());
        }
        out.join("\n")
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row, self.cursor_col)
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        let mut parser = std::mem::take(&mut self.parser);
        for &byte in bytes {
            parser.advance(self, byte);
        }
        self.parser = parser;
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let new_cols = cols.max(1);
        let new_rows = rows.max(1);
        for row in &mut self.grid {
            row.resize(new_cols, TerminalCell::default());
        }
        while self.grid.len() < new_rows {
            self.grid.push(vec![TerminalCell::default(); new_cols]);
        }
        while self.grid.len() > new_rows {
            if self.cursor_row > 0 {
                let top = self.grid.remove(0);
                self.push_scrollback(top);
                self.cursor_row = self.cursor_row.saturating_sub(1);
            } else {
                self.grid.pop();
            }
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
    }

    pub fn line_text(&self, visible_row: usize) -> Option<String> {
        self.grid
            .get(visible_row)
            .map(|row| row_cells_to_string(row).0)
    }

    pub fn build_render_frame(&self, scroll_offset_lines: usize, density: f32) -> RenderFrame {
        let scale = density.max(1.0);
        let font_size = 13.0 * scale;
        let line_height = font_size * 1.35;

        let total_history = self.scrollback.len();
        let total_lines = total_history + self.rows;
        let clamped_scroll = scroll_offset_lines.min(total_history);
        let first_visible_line = total_history.saturating_sub(clamped_scroll);

        let mut lines = Vec::with_capacity(self.rows);
        let mut cursor_byte_in_line = 0;

        for offset in 0..self.rows {
            let abs_line = first_visible_line + offset;
            let cells: &[TerminalCell] = if abs_line < total_history {
                self.scrollback[abs_line].as_slice()
            } else {
                let grid_idx = abs_line - total_history;
                self.grid[grid_idx].as_slice()
            };

            let (text, spans, col_bytes) = row_cells_to_styled(cells);
            if abs_line == total_history + self.cursor_row {
                cursor_byte_in_line = col_bytes
                    .get(self.cursor_col)
                    .copied()
                    .unwrap_or(text.len());
            }

            lines.push(RenderLine {
                line_number: abs_line + 1,
                text,
                spans,
            });
        }

        RenderFrame {
            lines,
            total_lines,
            first_visible_line,
            cursor_line: Some(total_history + self.cursor_row),
            cursor_byte_in_line,
            selection: None,
            scroll_x: 0.0,
            scroll_y: (first_visible_line as f32) * line_height,
            line_height,
            font_size,
            gutter_width: 0.0,
            indent_width: 0,
            show_indent_guides: false,
            soft_wrap: false,
            diagnostics: Vec::new(),
            folds: Vec::new(),
            matching_brackets: Vec::new(),
            search_highlights: Vec::new(),
            content_y_offset: None,
            background: self.theme.background,
            gutter_background: self.theme.background,
            gutter_text: self.theme.gutter_text,
            default_text: self.theme.foreground,
            cursor_color: self.theme.cursor,
            selection_color: self.theme.selection,
            active_line_color: self.theme.background,
        }
    }

    fn push_scrollback(&mut self, row: Vec<TerminalCell>) {
        if self.scrollback.len() >= MAX_SCROLLBACK {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(row);
    }

    fn newline(&mut self) {
        if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        } else {
            let top = self.grid.remove(0);
            if !self.in_alt_screen {
                self.push_scrollback(top);
            }
            self.grid.push(vec![TerminalCell::default(); self.cols]);
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.cursor_col >= self.cols {
            self.cursor_col = 0;
            self.newline();
        }
        if let Some(cell) = self
            .grid
            .get_mut(self.cursor_row)
            .and_then(|r| r.get_mut(self.cursor_col))
        {
            cell.ch = ch;
            cell.fg = self.current_fg;
            cell.bg = self.current_bg;
        }
        if let Some(uri) = self.active_hyperlink.as_ref() {
            let abs_line = self.scrollback.len() + self.cursor_row;
            self.hyperlinks
                .insert((abs_line, self.cursor_col), uri.clone());
        }
        self.cursor_col += 1;
    }

    fn apply_sgr(&mut self, params: &Params) {
        let mut iter = params.iter();
        while let Some(param) = iter.next() {
            let code = param[0];
            match code {
                0 => {
                    self.current_fg = DEFAULT_FG;
                    self.current_bg = DEFAULT_BG;
                }
                30..=37 => self.current_fg = ansi_16_color((code - 30) as u8, false),
                39 => self.current_fg = DEFAULT_FG,
                40..=47 => self.current_bg = ansi_16_color((code - 40) as u8, false),
                49 => self.current_bg = DEFAULT_BG,
                90..=97 => self.current_fg = ansi_16_color((code - 90) as u8, true),
                100..=107 => self.current_bg = ansi_16_color((code - 100) as u8, true),
                38 | 48 => {
                    let is_fg = code == 38;
                    if let Some(mode) = iter.next().and_then(|p| p.first().copied()) {
                        let color = match mode {
                            5 => iter
                                .next()
                                .and_then(|p| p.first().copied())
                                .map(|idx| ansi_256_color(idx as u8)),
                            2 => {
                                let r = iter.next().and_then(|p| p.first().copied());
                                let g = iter.next().and_then(|p| p.first().copied());
                                let b = iter.next().and_then(|p| p.first().copied());
                                match (r, g, b) {
                                    (Some(r), Some(g), Some(b)) => {
                                        Some(RgbaColor::new(r as u8, g as u8, b as u8, 255))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        if let Some(c) = color {
                            if is_fg {
                                self.current_fg = c;
                            } else {
                                self.current_bg = c;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl Perform for TerminalEmulator {
    fn print(&mut self, ch: char) {
        self.put_char(ch);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' | 0x0B | 0x0C => self.newline(),
            b'\r' => self.cursor_col = 0,
            0x08 => self.cursor_col = self.cursor_col.saturating_sub(1),
            b'\t' => {
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                while self.cursor_col < next_tab.min(self.cols) {
                    self.put_char(' ');
                }
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.len() >= 3 && params[0] == b"8" {
            let uri = String::from_utf8_lossy(params[2]).into_owned();
            self.active_hyperlink = if uri.is_empty() { None } else { Some(uri) };
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let first = params.iter().next().and_then(|p| p.first().copied()).unwrap_or(0);
        if intermediates == b"?" {
            match (action, first) {
                ('h', 1049 | 47 | 1047) if !self.in_alt_screen => {
                    self.alt_saved_grid = Some(self.grid.clone());
                    self.alt_saved_cursor = (self.cursor_row, self.cursor_col);
                    for row in &mut self.grid {
                        row.fill(TerminalCell::default());
                    }
                    self.cursor_row = 0;
                    self.cursor_col = 0;
                    self.in_alt_screen = true;
                }
                ('l', 1049 | 47 | 1047) if self.in_alt_screen => {
                    if let Some(saved) = self.alt_saved_grid.take() {
                        self.grid = saved;
                        self.resize(self.cols, self.rows);
                    }
                    self.cursor_row = self.alt_saved_cursor.0.min(self.rows - 1);
                    self.cursor_col = self.alt_saved_cursor.1.min(self.cols - 1);
                    self.in_alt_screen = false;
                }
                _ => {}
            }
            return;
        }
        match action {
            'A' => self.cursor_row = self.cursor_row.saturating_sub(first.max(1) as usize),
            'B' => self.cursor_row = (self.cursor_row + first.max(1) as usize).min(self.rows - 1),
            'C' => self.cursor_col = (self.cursor_col + first.max(1) as usize).min(self.cols - 1),
            'D' => self.cursor_col = self.cursor_col.saturating_sub(first.max(1) as usize),
            'H' | 'f' => {
                let mut iter = params.iter();
                let r = iter.next().and_then(|p| p.first().copied()).unwrap_or(1).max(1) as usize;
                let c = iter.next().and_then(|p| p.first().copied()).unwrap_or(1).max(1) as usize;
                self.cursor_row = (r - 1).min(self.rows - 1);
                self.cursor_col = (c - 1).min(self.cols - 1);
            }
            'J' => match first {
                0 => {
                    for cell in &mut self.grid[self.cursor_row][self.cursor_col..] {
                        *cell = TerminalCell::default();
                    }
                    for row in &mut self.grid[self.cursor_row + 1..] {
                        row.fill(TerminalCell::default());
                    }
                }
                2 | 3 => {
                    for row in &mut self.grid {
                        row.fill(TerminalCell::default());
                    }
                }
                _ => {}
            },
            'K' => match first {
                0 => {
                    for cell in &mut self.grid[self.cursor_row][self.cursor_col..] {
                        *cell = TerminalCell::default();
                    }
                }
                1 => {
                    for cell in &mut self.grid[self.cursor_row][..=self.cursor_col.min(self.cols - 1)] {
                        *cell = TerminalCell::default();
                    }
                }
                2 => self.grid[self.cursor_row].fill(TerminalCell::default()),
                _ => {}
            },
            'm' => {
                if params.is_empty() {
                    self.current_fg = DEFAULT_FG;
                    self.current_bg = DEFAULT_BG;
                } else {
                    self.apply_sgr(params);
                }
            }
            _ => {}
        }
    }
}

fn row_cells_to_string(cells: &[TerminalCell]) -> (String, Vec<usize>) {
    let mut text = String::with_capacity(cells.len());
    let mut col_bytes = Vec::with_capacity(cells.len() + 1);
    for cell in cells {
        col_bytes.push(text.len());
        text.push(cell.ch);
    }
    col_bytes.push(text.len());
    (text, col_bytes)
}

fn row_cells_to_styled(cells: &[TerminalCell]) -> (String, Vec<StyledSpan>, Vec<usize>) {
    let (text, col_bytes) = row_cells_to_string(cells);
    let mut spans = Vec::new();
    let mut current_start: Option<(usize, RgbaColor)> = None;

    for (idx, cell) in cells.iter().enumerate() {
        let byte_start = col_bytes[idx];
        match current_start {
            Some((start, color)) if color == cell.fg => {
                let _ = (start, byte_start);
            }
            Some((start, color)) => {
                if color != DEFAULT_FG {
                    spans.push(StyledSpan {
                        start_byte: start,
                        end_byte: byte_start,
                        color,
                    });
                }
                current_start = Some((byte_start, cell.fg));
            }
            None => current_start = Some((byte_start, cell.fg)),
        }
    }

    if let Some((start, color)) = current_start {
        if color != DEFAULT_FG && start < text.len() {
            spans.push(StyledSpan {
                start_byte: start,
                end_byte: text.len(),
                color,
            });
        }
    }

    (text, spans, col_bytes)
}

fn ansi_16_color(index: u8, bright: bool) -> RgbaColor {
    match (index, bright) {
        (0, false) => RgbaColor::new(40, 44, 52, 255),
        (1, false) => RgbaColor::new(224, 108, 117, 255),
        (2, false) => RgbaColor::new(152, 195, 121, 255),
        (3, false) => RgbaColor::new(229, 192, 123, 255),
        (4, false) => RgbaColor::new(97, 175, 239, 255),
        (5, false) => RgbaColor::new(198, 120, 221, 255),
        (6, false) => RgbaColor::new(86, 182, 194, 255),
        (7, false) => RgbaColor::new(171, 178, 191, 255),
        (0, true) => RgbaColor::new(92, 99, 112, 255),
        (1, true) => RgbaColor::new(240, 128, 137, 255),
        (2, true) => RgbaColor::new(172, 215, 141, 255),
        (3, true) => RgbaColor::new(245, 212, 143, 255),
        (4, true) => RgbaColor::new(125, 195, 255, 255),
        (5, true) => RgbaColor::new(218, 145, 240, 255),
        (6, true) => RgbaColor::new(110, 206, 218, 255),
        _ => RgbaColor::new(255, 255, 255, 255),
    }
}

fn ansi_256_color(idx: u8) -> RgbaColor {
    match idx {
        0..=7 => ansi_16_color(idx, false),
        8..=15 => ansi_16_color(idx - 8, true),
        16..=231 => {
            let n = idx - 16;
            let r = (n / 36) * 51;
            let g = ((n % 36) / 6) * 51;
            let b = (n % 6) * 51;
            RgbaColor::new(r, g, b, 255)
        }
        232..=255 => {
            let v = 8 + (idx - 232) * 10;
            RgbaColor::new(v, v, v, 255)
        }
    }
}

pub fn detect_error_location(line_text: &str) -> Option<(String, usize, usize)> {
    for token in line_text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | '\'' | '"'));
        let parts: Vec<&str> = cleaned.split(':').collect();
        if parts.len() >= 2 {
            let path = parts[0];
            if !path.contains('.') && !path.contains('/') {
                continue;
            }
            if let Ok(line) = parts[1].parse::<usize>() {
                let col = parts
                    .get(2)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1);
                return Some((path.to_owned(), line, col));
            }
        }
    }
    None
}

pub fn emit_location_if_detected(line_text: &str, bus: &SuiteEventBus) -> bool {
    if let Some((path, line, col)) = detect_error_location(line_text) {
        bus.publish(SuiteEvent::OpenLocation { path, line, col });
        true
    } else {
        false
    }
}

pub struct PtySession {
    emulator: Arc<Mutex<TerminalEmulator>>,
    #[cfg(unix)]
    master_fd: libc::c_int,
    #[cfg(unix)]
    child_pid: libc::pid_t,
}

impl PtySession {
    pub fn spawn(
        cols: usize,
        rows: usize,
        on_dirty: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        Self::spawn_in_dir(cols, rows, None, on_dirty)
    }

    pub fn spawn_in_dir(
        cols: usize,
        rows: usize,
        working_dir: Option<&std::path::Path>,
        on_dirty: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let emulator = Arc::new(Mutex::new(TerminalEmulator::new(cols, rows)));
        #[cfg(unix)]
        {
            Self::spawn_unix(emulator, cols, rows, working_dir, on_dirty)
        }
        #[cfg(not(unix))]
        {
            let _ = (working_dir, on_dirty);
            Ok(Self { emulator })
        }
    }

    pub fn emulator(&self) -> &Arc<Mutex<TerminalEmulator>> {
        &self.emulator
    }

    pub fn write_bytes(&self, data: &[u8]) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            let mut offset = 0;
            while offset < data.len() {
                let written = unsafe {
                    libc::write(
                        self.master_fd,
                        data[offset..].as_ptr().cast(),
                        data.len() - offset,
                    )
                };
                if written < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                offset += written as usize;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let mut guard = self
                .emulator
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.feed_bytes(data);
            Ok(())
        }
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        {
            let mut guard = self
                .emulator
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.resize(cols, rows);
        }
        #[cfg(unix)]
        unsafe {
            let ws = libc::winsize {
                ws_row: rows.max(1) as u16,
                ws_col: cols.max(1) as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            libc::ioctl(self.master_fd, libc::TIOCSWINSZ, &ws);
        }
    }

    #[cfg(unix)]
    fn spawn_unix(
        emulator: Arc<Mutex<TerminalEmulator>>,
        cols: usize,
        rows: usize,
        working_dir: Option<&std::path::Path>,
        on_dirty: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        use std::ffi::CString;

        let working_dir_cstr = working_dir
            .filter(|dir| dir.exists())
            .and_then(|dir| dir.to_str())
            .and_then(|s| CString::new(s).ok());

        let mut master_fd: libc::c_int = -1;
        let mut slave_fd: libc::c_int = -1;
        let mut ws = libc::winsize {
            ws_row: rows.max(1) as u16,
            ws_col: cols.max(1) as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        let rc = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut ws,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }

        let pid = unsafe { libc::fork() };
        if pid < 0 {
            unsafe {
                libc::close(master_fd);
                libc::close(slave_fd);
            }
            return Err(std::io::Error::last_os_error());
        }

        if pid == 0 {
            unsafe {
                libc::close(master_fd);
                libc::setsid();
                libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0);
                libc::dup2(slave_fd, libc::STDIN_FILENO);
                libc::dup2(slave_fd, libc::STDOUT_FILENO);
                libc::dup2(slave_fd, libc::STDERR_FILENO);
                if slave_fd > libc::STDERR_FILENO {
                    libc::close(slave_fd);
                }

                if let Some(dir_c) = working_dir_cstr.as_ref() {
                    libc::chdir(dir_c.as_ptr());
                    if let Ok(k_home) = CString::new("HOME") {
                        libc::setenv(k_home.as_ptr(), dir_c.as_ptr(), 1);
                    }
                }
                if let (Ok(k_term), Ok(v_term), Ok(k_color), Ok(v_color)) = (
                    CString::new("TERM"),
                    CString::new("xterm-256color"),
                    CString::new("COLORTERM"),
                    CString::new("truecolor"),
                ) {
                    libc::setenv(k_term.as_ptr(), v_term.as_ptr(), 1);
                    libc::setenv(k_color.as_ptr(), v_color.as_ptr(), 1);
                }
                let shell_path = if std::path::Path::new("/system/bin/sh").exists() {
                    "/system/bin/sh"
                } else {
                    "/bin/sh"
                };
                if let Ok(c_shell) = CString::new(shell_path) {
                    let argv = [c_shell.as_ptr(), std::ptr::null()];
                    libc::execv(c_shell.as_ptr(), argv.as_ptr());
                }
                libc::_exit(127);
            }
        }

        unsafe {
            libc::close(slave_fd);
        }

        let reader_emu = Arc::clone(&emulator);
        let _ = std::thread::Builder::new()
            .name("devsuite-pty-reader".to_owned())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    let n = unsafe { libc::read(master_fd, buf.as_mut_ptr().cast(), buf.len()) };
                    if n <= 0 {
                        break;
                    }
                    {
                        let mut guard = reader_emu
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        guard.feed_bytes(&buf[..n as usize]);
                    }
                    on_dirty();
                }
            });

        Ok(Self {
            emulator,
            master_fd,
            child_pid: pid,
        })
    }
}

#[cfg(unix)]
impl Drop for PtySession {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.master_fd);
            libc::kill(self.child_pid, libc::SIGHUP);
            libc::waitpid(self.child_pid, std::ptr::null_mut(), libc::WNOHANG);
        }
    }
}

#[derive(Default)]
pub struct TerminalManager {
    sessions: HashMap<usize, PtySession>,
    active_id: Option<usize>,
    next_id: usize,
}

impl TerminalManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_session(
        &mut self,
        cols: usize,
        rows: usize,
        on_dirty: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<usize> {
        let session = PtySession::spawn(cols, rows, on_dirty)?;
        self.next_id += 1;
        let id = self.next_id;
        self.sessions.insert(id, session);
        self.active_id = Some(id);
        Ok(id)
    }

    pub fn switch_session(&mut self, id: usize) -> bool {
        if self.sessions.contains_key(&id) {
            self.active_id = Some(id);
            true
        } else {
            false
        }
    }

    pub fn close_session(&mut self, id: usize) -> bool {
        let removed = self.sessions.remove(&id).is_some();
        if self.active_id == Some(id) {
            self.active_id = self.sessions.keys().copied().min();
        }
        removed
    }

    pub fn active_id(&self) -> Option<usize> {
        self.active_id
    }

    pub fn active_session(&self) -> Option<&PtySession> {
        self.active_id.and_then(|id| self.sessions.get(&id))
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{detect_error_location, emit_location_if_detected, TerminalEmulator, TerminalManager};
    use shared_abi::{RgbaColor, SuiteEvent, SuiteEventBus, SuiteTheme};

    #[test]
    fn parses_ansi_colors_cursor_and_scrollback() {
        let mut term = TerminalEmulator::new(20, 3);
        term.feed_bytes(b"\x1b[31mERR\x1b[0m\r\nline2\r\nline3\r\nline4");

        assert_eq!(term.scrollback_len(), 1);
        assert_eq!(term.line_text(0).unwrap().trim_end(), "line2");
        assert_eq!(term.line_text(2).unwrap().trim_end(), "line4");

        let frame = term.build_render_frame(1, 2.0);
        assert_eq!(frame.first_visible_line, 0);
        assert_eq!(frame.lines[0].text.trim_end(), "ERR");
        assert_eq!(frame.lines[0].spans[0].color, RgbaColor::new(224, 108, 117, 255));
    }

    #[test]
    fn supports_256_and_truecolor_sgr() {
        let mut term = TerminalEmulator::new(16, 2);
        term.feed_bytes(b"\x1b[38;2;10;20;30mRGB\x1b[0m");
        let frame = term.build_render_frame(0, 1.0);
        assert_eq!(frame.lines[0].spans[0].color, RgbaColor::new(10, 20, 30, 255));
    }

    #[test]
    fn detects_error_location_and_publishes_to_event_bus() {
        let bus = SuiteEventBus::new();
        assert!(emit_location_if_detected("  --> src/main.rs:42:10", &bus));
        assert_eq!(
            detect_error_location("at foo (src/App.kt:19)"),
            Some(("src/App.kt".to_owned(), 19, 1))
        );
        assert_eq!(
            bus.drain(),
            vec![SuiteEvent::OpenLocation {
                path: "src/main.rs".to_owned(),
                line: 42,
                col: 10
            }]
        );
    }

    #[test]
    fn searches_scrollback_extracts_selection_and_parses_osc8_hyperlinks() {
        let mut term = TerminalEmulator::new(32, 3);
        term.set_theme(SuiteTheme::nord());
        term.feed_bytes(
            b"first error\r\nsecond line\r\n\x1b]8;;https://example.com\x07link\x1b]8;;\x07\r\nfourth",
        );

        let hits = term.search_scrollback("error");
        assert_eq!(hits, vec![(0, 6)]);

        assert_eq!(term.hyperlink_at(1, 0), Some("https://example.com"));
        assert_eq!(term.extract_text(1, 0, 1, 3), "link");

        let mgr = TerminalManager::new();
        assert_eq!(mgr.session_count(), 0);

        let mut alt = TerminalEmulator::new(16, 2);
        alt.feed_bytes(b"primary");
        alt.feed_bytes(b"\x1b[?1049hALT");
        assert_eq!(alt.line_text(0).unwrap().trim_end(), "ALT");
        alt.feed_bytes(b"\x1b[?1049l");
        assert_eq!(alt.line_text(0).unwrap().trim_end(), "primary");
    }
}

use crate::synctex::{SyncTexIndex, SyncTexLocation, SyncTexTarget};
use crate::{
    PdfColorMode, PdfLinkAnnotation, PdfLinkTarget, PdfOutlineItem, PdfRect, PdfSearchMatch,
};
use pdfium_render::prelude::*;
use std::path::Path;

#[derive(Debug)]
pub enum PdfError {
    LibraryLoad(String),
    DocumentOpen(String),
    InvalidPage(usize),
    Render(String),
    Text(String),
}

impl std::fmt::Display for PdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LibraryLoad(m) => write!(f, "failed to load PDFium library: {m}"),
            Self::DocumentOpen(m) => write!(f, "failed to open PDF document: {m}"),
            Self::InvalidPage(p) => write!(f, "invalid PDF page index: {p}"),
            Self::Render(m) => write!(f, "failed to render PDF page: {m}"),
            Self::Text(m) => write!(f, "failed to read PDF text: {m}"),
        }
    }
}

impl std::error::Error for PdfError {}

/// Holds the dynamically loaded PDFium library instance.
pub struct PdfEngine {
    pdfium: Pdfium,
}

impl PdfEngine {
    /// Load PDFium from an explicit path (e.g. `nativeLibraryDir/libpdfium.so`) or system path.
    pub fn load(pdfium_lib_path: Option<&Path>) -> Result<Self, PdfError> {
        let bindings = match pdfium_lib_path {
            Some(path) => Pdfium::bind_to_library(path)
                .map_err(|e| PdfError::LibraryLoad(e.to_string()))?,
            None => Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path("./"))
                .or_else(|_| Pdfium::bind_to_system_library())
                .map_err(|e| PdfError::LibraryLoad(e.to_string()))?,
        };
        Ok(Self {
            pdfium: Pdfium::new(bindings),
        })
    }

    /// Open a PDF file and automatically load an adjacent `.synctex.gz` / `.synctex` if present.
    pub fn open_file(&self, pdf_path: &Path) -> Result<PdfDocument<'_>, PdfError> {
        let doc = self
            .pdfium
            .load_pdf_from_file(pdf_path, None)
            .map_err(|e| PdfError::DocumentOpen(e.to_string()))?;

        let synctex = find_adjacent_synctex(pdf_path).and_then(|p| SyncTexIndex::from_file(&p).ok());

        Ok(PdfDocument { inner: doc, synctex })
    }
}

fn find_adjacent_synctex(pdf_path: &Path) -> Option<std::path::PathBuf> {
    let parent = pdf_path.parent()?;
    let stem = pdf_path.file_stem()?.to_str()?;
    let gz = parent.join(format!("{stem}.synctex.gz"));
    if gz.exists() {
        return Some(gz);
    }
    let plain = parent.join(format!("{stem}.synctex"));
    if plain.exists() {
        return Some(plain);
    }
    None
}

/// Convert a PDFium bottom-left rect to a top-left PDF-points rect.
fn pdfium_rect_to_top_left(rect: pdfium_render::prelude::PdfRect, page_height_pt: f32) -> PdfRect {
    let left = rect.left().value;
    let right = rect.right().value;
    let bottom = rect.bottom().value;
    let top = rect.top().value;
    PdfRect {
        x_pt: left.min(right),
        y_pt: page_height_pt - top.max(bottom),
        width_pt: (right - left).abs(),
        height_pt: (top - bottom).abs(),
    }
}

/// Apply `PdfColorMode` directly to an RGBA8 pixel buffer in place.
pub fn apply_color_mode_rgba(pixels: &mut [u8], mode: PdfColorMode) {
    match mode {
        PdfColorMode::Normal => {}
        PdfColorMode::Inverted => {
            // Smart dark mode: invert luminance cleanly while keeping hue/saturation readable.
            for px in pixels.chunks_exact_mut(4) {
                let r = 255.0 - px[0] as f32;
                let g = 255.0 - px[1] as f32;
                let b = 255.0 - px[2] as f32;
                // Slightly soften pure black background to comfortable dark charcoal (#121212-ish)
                px[0] = (r * 0.90 + 18.0).clamp(0.0, 255.0) as u8;
                px[1] = (g * 0.90 + 18.0).clamp(0.0, 255.0) as u8;
                px[2] = (b * 0.90 + 20.0).clamp(0.0, 255.0) as u8;
            }
        }
        PdfColorMode::Sepia => {
            for px in pixels.chunks_exact_mut(4) {
                let r = px[0] as f32;
                let g = px[1] as f32;
                let b = px[2] as f32;
                px[0] = (r * 0.96 + g * 0.04).min(255.0) as u8;
                px[1] = (r * 0.06 + g * 0.87 + b * 0.02).min(255.0) as u8;
                px[2] = (r * 0.04 + g * 0.06 + b * 0.72).min(255.0) as u8;
            }
        }
    }
}

pub struct PdfDocument<'a> {
    inner: pdfium_render::prelude::PdfDocument<'a>,
    synctex: Option<SyncTexIndex>,
}

impl<'a> PdfDocument<'a> {
    pub fn page_count(&self) -> usize {
        self.inner.pages().len() as usize
    }

    pub fn page_size_pt(&self, page_index: usize) -> Option<(f32, f32)> {
        let page = self.inner.pages().get(page_index as PdfPageIndex).ok()?;
        Some((page.width().value, page.height().value))
    }

    pub fn render_page_rgba(
        &self,
        page_index: usize,
        width_px: u32,
        height_px: u32,
        color_mode: PdfColorMode,
    ) -> Result<Vec<u8>, PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;

        let req_w = width_px.max(1);
        let req_h = height_px.max(1);
        let config = PdfRenderConfig::new()
            .set_target_width(req_w as Pixels)
            .set_maximum_height(req_h as Pixels)
            .set_format(PdfBitmapFormat::BGRA);

        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| PdfError::Render(e.to_string()))?;

        let actual_w = (bitmap.width() as usize).max(1);
        let actual_h = (bitmap.height() as usize).max(1);
        let src_rgba = bitmap.as_rgba_bytes();

        // Always emit exact (req_w x req_h) RGBA stride so Android Bitmap never shears
        // when PDFium rounds actual_w down by 1px to preserve aspect ratio.
        let mut rgba = if actual_w == req_w as usize && actual_h == req_h as usize {
            src_rgba
        } else {
            let dst_w = req_w as usize;
            let dst_h = req_h as usize;
            let mut out = vec![255u8; dst_w * dst_h * 4];
            let copy_w = actual_w.min(dst_w) * 4;
            let copy_h = actual_h.min(dst_h);
            for y in 0..copy_h {
                let s_off = y * actual_w * 4;
                let d_off = y * dst_w * 4;
                if s_off + copy_w <= src_rgba.len() && d_off + copy_w <= out.len() {
                    out[d_off..d_off + copy_w].copy_from_slice(&src_rgba[s_off..s_off + copy_w]);
                }
            }
            out
        };

        apply_color_mode_rgba(&mut rgba, color_mode);
        Ok(rgba)
    }

    /// True native tile rendering via `pdfium-render`'s public transform + clip API.
    /// Allocates only a `(tile_w x tile_h)` bitmap buffer even when `full_w x full_h` is huge.
    #[allow(clippy::too_many_arguments)]
    pub fn render_tile_rgba(
        &self,
        page_index: usize,
        full_w_px: u32,
        full_h_px: u32,
        tile_x_px: u32,
        tile_y_px: u32,
        tile_w_px: u32,
        tile_h_px: u32,
        color_mode: PdfColorMode,
    ) -> Result<Vec<u8>, PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;

        let fw = full_w_px.max(1) as f32;
        let fh = full_h_px.max(1) as f32;
        let tw = tile_w_px.max(1) as Pixels;
        let th = tile_h_px.max(1) as Pixels;
        let page_w_pt = page.width().value.max(1.0);
        let page_h_pt = page.height().value.max(1.0);
        let width_scale = fw / page_w_pt;
        let height_scale = fh / page_h_pt;

        let tx_pt = -(tile_x_px as f32) / width_scale;
        let ty_pt = -(fh - (tile_y_px as f32) - (th as f32)) / height_scale;

        let config = PdfRenderConfig::new()
            .set_target_size(full_w_px.max(1) as Pixels, full_h_px.max(1) as Pixels)
            .translate(PdfPoints::new(tx_pt), PdfPoints::new(ty_pt))
            .map_err(|e| PdfError::Render(e.to_string()))?
            .clip(0, 0, tw, th)
            .set_format(PdfBitmapFormat::BGRA);

        let mut bitmap = PdfBitmap::empty(tw, th, PdfBitmapFormat::BGRA, page.bindings())
            .map_err(|e| PdfError::Render(e.to_string()))?;
        page.render_into_bitmap_with_config(&mut bitmap, &config)
            .map_err(|e| PdfError::Render(e.to_string()))?;

        let mut rgba = bitmap.as_rgba_bytes();
        apply_color_mode_rgba(&mut rgba, color_mode);
        Ok(rgba)
    }

    /// Select text between two top-left PDF-point coordinates and return `(text, merged_line_rects)`.
    pub fn select_text_range(
        &self,
        page_index: usize,
        x1_pt: f32,
        y1_pt: f32,
        x2_pt: f32,
        y2_pt: f32,
    ) -> Result<(String, Vec<PdfRect>), PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;
        let page_h = page.height().value;
        let text = page.text().map_err(|e| PdfError::Text(e.to_string()))?;

        let mut char_items: Vec<(char, PdfRect)> = Vec::new();
        for ch in text.chars().iter() {
            let Some(s) = ch.unicode_string() else { continue };
            let Some(c) = s.chars().next() else { continue };
            let Ok(bounds) = ch.loose_bounds() else { continue };
            char_items.push((c, pdfium_rect_to_top_left(bounds, page_h)));
        }
        if char_items.is_empty() {
            return Ok((String::new(), Vec::new()));
        }

        let nearest = |tx: f32, ty: f32| -> usize {
            let mut best_idx = 0usize;
            let mut best_score = f32::MAX;
            for (i, (_, r)) in char_items.iter().enumerate() {
                let cx = r.x_pt + r.width_pt * 0.5;
                let cy = r.y_pt + r.height_pt * 0.5;
                let dx = cx - tx;
                let dy = cy - ty;
                // Weight vertical distance slightly higher so lines stay intuitive
                let score = dy * dy * 4.0 + dx * dx;
                if score < best_score {
                    best_score = score;
                    best_idx = i;
                }
            }
            best_idx
        };

        let i1 = nearest(x1_pt, y1_pt);
        let i2 = nearest(x2_pt, y2_pt);
        let (mut start, mut end) = if i1 <= i2 { (i1, i2) } else { (i2, i1) };

        // Snap single-point long-press to full word boundaries instead of arbitrary fixed width.
        let is_point_tap = (x2_pt - x1_pt).abs() < 2.0 && (y2_pt - y1_pt).abs() < 2.0;
        if is_point_tap && char_items[start].0.is_alphanumeric() {
            while start > 0 && char_items[start - 1].0.is_alphanumeric() {
                start -= 1;
            }
            while end + 1 < char_items.len() && char_items[end + 1].0.is_alphanumeric() {
                end += 1;
            }
        }

        let mut selected_text = String::new();
        let mut rects: Vec<PdfRect> = Vec::new();
        for (c, r) in &char_items[start..=end] {
            selected_text.push(*c);
            if *c == '\r' || *c == '\n' {
                continue;
            }
            if let Some(last) = rects.last_mut() {
                let same_line = (r.y_pt - last.y_pt).abs() < last.height_pt.max(r.height_pt) * 0.6;
                if same_line && r.x_pt >= last.x_pt - 2.0 {
                    let right = (last.x_pt + last.width_pt).max(r.x_pt + r.width_pt);
                    let bottom = (last.y_pt + last.height_pt).max(r.y_pt + r.height_pt);
                    last.y_pt = last.y_pt.min(r.y_pt);
                    last.width_pt = (right - last.x_pt).max(0.0);
                    last.height_pt = (bottom - last.y_pt).max(0.0);
                    continue;
                }
            }
            rects.push(r.clone());
        }

        Ok((selected_text.trim().to_string(), rects))
    }

    pub fn extract_page_text(&self, page_index: usize) -> Result<String, PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;
        let text = page.text().map_err(|e| PdfError::Text(e.to_string()))?;
        Ok(text.all())
    }

    pub fn extract_text_in_rect(&self, page_index: usize, rect: PdfRect) -> Result<String, PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;
        let page_h = page.height().value;
        let pdf_rect = pdfium_render::prelude::PdfRect::new(
            PdfPoints::new(page_h - (rect.y_pt + rect.height_pt)),
            PdfPoints::new(rect.x_pt),
            PdfPoints::new(page_h - rect.y_pt),
            PdfPoints::new(rect.x_pt + rect.width_pt),
        );
        let text = page.text().map_err(|e| PdfError::Text(e.to_string()))?;
        Ok(text.inside_rect(pdf_rect))
    }

    pub fn search(&self, query: &str, case_sensitive: bool) -> Result<Vec<PdfSearchMatch>, PdfError> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let mut results = Vec::new();
        let options = PdfSearchOptions::new().match_case(case_sensitive);

        for (page_idx, page) in self.inner.pages().iter().enumerate() {
            let page_h = page.height().value;
            let Ok(text) = page.text() else {
                continue;
            };
            let Ok(search) = text.search(query, &options) else {
                continue;
            };
            for segments in search.iter(PdfSearchDirection::SearchForward) {
                let mut rects = Vec::new();
                for seg in segments.iter() {
                    rects.push(pdfium_rect_to_top_left(seg.bounds(), page_h));
                }
                if !rects.is_empty() {
                    results.push(PdfSearchMatch {
                        page: page_idx,
                        rects,
                    });
                }
            }
        }
        Ok(results)
    }

    pub fn page_links(&self, page_index: usize) -> Result<Vec<PdfLinkAnnotation>, PdfError> {
        let page = self
            .inner
            .pages()
            .get(page_index as PdfPageIndex)
            .map_err(|_| PdfError::InvalidPage(page_index))?;
        let page_h = page.height().value;
        let mut links = Vec::new();

        for link in page.links().iter() {
            let Ok(bounds) = link.rect() else {
                continue;
            };
            let rect = pdfium_rect_to_top_left(bounds, page_h);

            let target = if let Some(action) = link.action() {
                match action {
                    PdfAction::Uri(uri_action) => uri_action
                        .uri()
                        .ok()
                        .map(PdfLinkTarget::ExternalUri),
                    PdfAction::LocalDestination(local) => local.destination().ok().and_then(|d| {
                        let page_idx = d.page_index().ok()? as usize;
                        Some(PdfLinkTarget::InternalPage {
                            page: page_idx,
                            x_pt: None,
                            y_pt: None,
                        })
                    }),
                    _ => None,
                }
            } else if let Some(dest) = link.destination() {
                dest.page_index().ok().map(|p| PdfLinkTarget::InternalPage {
                    page: p as usize,
                    x_pt: None,
                    y_pt: None,
                })
            } else {
                None
            };

            if let Some(target) = target {
                links.push(PdfLinkAnnotation { rect, target });
            }
        }
        Ok(links)
    }

    pub fn outline(&self) -> Vec<PdfOutlineItem> {
        let mut out = Vec::new();
        for bookmark in self.inner.bookmarks().iter() {
            let title = bookmark.title().unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let page = bookmark
                .destination()
                .and_then(|d| d.page_index().ok())
                .or_else(|| {
                    bookmark.action().and_then(|a| {
                        if let PdfAction::LocalDestination(local) = a {
                            local.destination().ok()?.page_index().ok()
                        } else {
                            None
                        }
                    })
                })
                .map(|p| p as usize);
            out.push(PdfOutlineItem {
                title,
                page,
                level: 0,
            });
        }
        out
    }

    pub fn reload_synctex(&mut self, synctex_path: &Path) -> std::io::Result<()> {
        self.synctex = Some(SyncTexIndex::from_file(synctex_path)?);
        Ok(())
    }

    pub fn synctex_inverse(
        &self,
        page_1based: usize,
        x_pt: f32,
        y_pt: f32,
    ) -> Option<SyncTexLocation> {
        self.synctex.as_ref()?.inverse_search(page_1based, x_pt, y_pt)
    }

    pub fn synctex_forward(&self, file_query: &str, line_1based: usize) -> Option<SyncTexTarget> {
        self.synctex.as_ref()?.forward_search(file_query, line_1based)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_modes_transform_rgba_pixels() {
        let mut white = [255u8, 255, 255, 255];
        apply_color_mode_rgba(&mut white, PdfColorMode::Normal);
        assert_eq!(white, [255, 255, 255, 255]);

        apply_color_mode_rgba(&mut white, PdfColorMode::Inverted);
        assert!(white[0] < 30 && white[1] < 30 && white[2] < 30);
        assert_eq!(white[3], 255);

        let mut black = [0u8, 0, 0, 255];
        apply_color_mode_rgba(&mut black, PdfColorMode::Inverted);
        assert!(black[0] > 230 && black[1] > 230 && black[2] > 230);

        let mut sepia = [255u8, 255, 255, 255];
        apply_color_mode_rgba(&mut sepia, PdfColorMode::Sepia);
        assert!(sepia[0] >= sepia[1] && sepia[1] >= sepia[2]);
    }
}

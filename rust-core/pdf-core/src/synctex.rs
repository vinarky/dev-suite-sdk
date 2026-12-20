use flate2::read::GzDecoder;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncTexLocation {
    pub file: String,
    pub line: usize,
    pub column: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SyncTexTarget {
    pub page: usize,
    pub x_pt: f32,
    pub y_pt: f32,
    pub width_pt: f32,
    pub height_pt: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct SyncTexBox {
    page: usize,
    file_id: u32,
    line: usize,
    column: Option<usize>,
    x_pt: f32,
    y_pt: f32,
    width_pt: f32,
    height_pt: f32,
    depth_pt: f32,
}

#[derive(Debug, Default, Clone)]
pub struct SyncTexIndex {
    inputs: HashMap<u32, String>,
    boxes_by_page: HashMap<usize, Vec<SyncTexBox>>,
    boxes_by_file_line: HashMap<(u32, usize), Vec<usize>>,
    all_boxes: Vec<SyncTexBox>,
    unit: f64,
    magnification: f64,
    x_offset_sp: f64,
    y_offset_sp: f64,
}

impl SyncTexIndex {
    /// Load a `.synctex.gz` or plain `.synctex` file from disk.
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let is_gz = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gz"));
        let mut content = String::new();
        if is_gz {
            let mut decoder = GzDecoder::new(file);
            decoder.read_to_string(&mut content)?;
        } else {
            let mut reader = io::BufReader::new(file);
            reader.read_to_string(&mut content)?;
        }
        Ok(Self::parse(&content))
    }

    /// Parse uncompressed SyncTeX text format.
    pub fn parse(content: &str) -> Self {
        let mut index = Self {
            unit: 1.0,
            magnification: 1000.0,
            x_offset_sp: 0.0,
            y_offset_sp: 0.0,
            ..Default::default()
        };

        let mut current_page: usize = 0;
        let mut in_content = false;

        for raw_line in content.lines() {
            let line = raw_line.trim_end();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("Input:") {
                if let Some((id_str, path)) = rest.split_once(':') {
                    if let Ok(id) = id_str.parse::<u32>() {
                        index.inputs.insert(id, path.to_owned());
                    }
                }
                continue;
            }
            if !in_content {
                if line == "Content:" {
                    in_content = true;
                    continue;
                }
                if let Some(val) = line.strip_prefix("Unit:") {
                    if let Ok(v) = val.trim().parse::<f64>() {
                        if v > 0.0 {
                            index.unit = v;
                        }
                    }
                } else if let Some(val) = line.strip_prefix("Magnification:") {
                    if let Ok(v) = val.trim().parse::<f64>() {
                        if v > 0.0 {
                            index.magnification = v;
                        }
                    }
                } else if let Some(val) = line.strip_prefix("X Offset:") {
                    if let Ok(v) = val.trim().parse::<f64>() {
                        index.x_offset_sp = v;
                    }
                } else if let Some(val) = line.strip_prefix("Y Offset:") {
                    if let Ok(v) = val.trim().parse::<f64>() {
                        index.y_offset_sp = v;
                    }
                }
                continue;
            }

            if line == "Postamble:" {
                break;
            }
            if let Some(rest) = line.strip_prefix('{') {
                if let Ok(page_num) = rest.trim().parse::<usize>() {
                    current_page = page_num;
                }
                continue;
            }
            if current_page == 0 {
                continue;
            }

            let first = line.as_bytes()[0];
            if matches!(first, b'h' | b'v' | b'x' | b'g' | b'k' | b'$') {
                if let Some(b) = index.parse_record(current_page, &line[1..]) {
                    let idx = index.all_boxes.len();
                    index
                        .boxes_by_page
                        .entry(current_page)
                        .or_default()
                        .push(b.clone());
                    index
                        .boxes_by_file_line
                        .entry((b.file_id, b.line))
                        .or_default()
                        .push(idx);
                    index.all_boxes.push(b);
                }
            }
        }

        index
    }

    fn sp_to_pt(&self, val_unit: f64, is_offset: bool) -> f32 {
        // SyncTeX stores coordinates in `unit * scaled_points`.
        // 1 PDF point (bp) = 65781.76 sp (or 65536 * 72.27 / 72).
        const SP_PER_BP: f64 = 65_781.76;
        let mag = self.magnification / 1000.0;
        let sp = if is_offset {
            val_unit * self.unit * mag
        } else {
            val_unit
        };
        (sp / SP_PER_BP) as f32
    }

    fn parse_record(&self, page: usize, rest: &str) -> Option<SyncTexBox> {
        let (tag_col, geom) = rest.split_once(':')?;
        let (file_str, line_str) = tag_col.split_once(',')?;
        let file_id = file_str.parse::<u32>().ok()?;
        let (line_num, col) = if let Some((l, c)) = line_str.split_once(',') {
            (l.parse::<usize>().ok()?, c.parse::<usize>().ok())
        } else {
            (line_str.parse::<usize>().ok()?, None)
        };
        if line_num == 0 {
            return None;
        }

        let (coords_part, whd_part) = geom.split_once(':').unwrap_or((geom, ""));
        let (x_str, y_str) = coords_part.split_once(',')?;
        let raw_x = x_str.parse::<f64>().ok()?;
        let raw_y = y_str.parse::<f64>().ok()?;

        let mut raw_w = 0.0;
        let mut raw_h = 0.0;
        let mut raw_d = 0.0;
        if !whd_part.is_empty() {
            let mut parts = whd_part.split(',');
            raw_w = parts.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            raw_h = parts.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
            raw_d = parts.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        }

        let x_pt = self.sp_to_pt(raw_x, true) + self.sp_to_pt(self.x_offset_sp, false);
        let y_pt = self.sp_to_pt(raw_y, true) + self.sp_to_pt(self.y_offset_sp, false);
        let width_pt = self.sp_to_pt(raw_w.max(0.0), true);
        let height_pt = self.sp_to_pt(raw_h.max(0.0), true);
        let depth_pt = self.sp_to_pt(raw_d.max(0.0), true);

        Some(SyncTexBox {
            page,
            file_id,
            line: line_num,
            column: col,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
            depth_pt,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.all_boxes.is_empty()
    }

    /// Map a tap on a PDF page (1-based page, coordinates in PDF points from top-left)
    /// back to a source `(file, line, column)`.
    pub fn inverse_search(&self, page: usize, x_pt: f32, y_pt: f32) -> Option<SyncTexLocation> {
        let boxes = self.boxes_by_page.get(&page)?;
        let mut best: Option<(&SyncTexBox, f32)> = None;

        for b in boxes {
            let top = b.y_pt - b.height_pt;
            let bottom = b.y_pt + b.depth_pt;
            let left = b.x_pt;
            let right = b.x_pt + b.width_pt;

            let dx = if x_pt < left {
                left - x_pt
            } else if x_pt > right {
                x_pt - right
            } else {
                0.0
            };
            let dy = if y_pt < top {
                top - y_pt
            } else if y_pt > bottom {
                y_pt - bottom
            } else {
                0.0
            };
            // Strongly prefer vertical proximity (same line) and smallest box when inside.
            let area_tie = (b.width_pt * (b.height_pt + b.depth_pt)).min(50_000.0) * 1e-4;
            let score = dy * dy * 4.0 + dx * dx + area_tie;
            if best.is_none_or(|(_, s)| score < s) {
                best = Some((b, score));
            }
        }

        let (chosen, _) = best?;
        let file = self.inputs.get(&chosen.file_id)?.clone();
        Some(SyncTexLocation {
            file,
            line: chosen.line,
            column: chosen.column,
        })
    }

    /// Map a source `(file, line_1based)` to a target PDF page and bounding box.
    /// Matches by full path or trailing filename so relative/absolute paths both work.
    pub fn forward_search(&self, file_query: &str, line: usize) -> Option<SyncTexTarget> {
        let norm_query = file_query.replace('\\', "/");
        let file_name = Path::new(&norm_query)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&norm_query);

        let matching_ids: Vec<u32> = self
            .inputs
            .iter()
            .filter(|(_, p)| {
                let norm_p = p.replace('\\', "/");
                norm_p == norm_query
                    || norm_p.ends_with(&format!("/{file_name}"))
                    || norm_p == file_name
            })
            .map(|(&id, _)| id)
            .collect();

        if matching_ids.is_empty() {
            return None;
        }

        // Exact line match first
        for &fid in &matching_ids {
            if let Some(indices) = self.boxes_by_file_line.get(&(fid, line)) {
                if let Some(&idx) = indices.first() {
                    let b = &self.all_boxes[idx];
                    return Some(SyncTexTarget {
                        page: b.page,
                        x_pt: b.x_pt,
                        y_pt: b.y_pt - b.height_pt,
                        width_pt: b.width_pt,
                        height_pt: (b.height_pt + b.depth_pt).max(1.0),
                    });
                }
            }
        }

        // Nearest line in the same file
        let mut nearest: Option<(&SyncTexBox, usize)> = None;
        for b in &self.all_boxes {
            if matching_ids.contains(&b.file_id) {
                let dist = b.line.abs_diff(line);
                if nearest.is_none_or(|(_, best_d)| dist < best_d) {
                    nearest = Some((b, dist));
                }
            }
        }
        nearest.map(|(b, _)| SyncTexTarget {
            page: b.page,
            x_pt: b.x_pt,
            y_pt: b.y_pt - b.height_pt,
            width_pt: b.width_pt,
            height_pt: (b.height_pt + b.depth_pt).max(1.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    const SAMPLE_SYNCTEX: &str = "\
SyncTeX Version:1
Input:1:/projects/demo/main.tex
Input:2:/projects/demo/chapter1.tex
Unit:1
Magnification:1000
X Offset:0
Y Offset:0
Content:
{1
h1,12:4736286,6578176:13156352,657817,131563
x2,45,3:4736286,9867264
}1
{2
h2,80:4736286,13156352:19734528,657817,131563
}2
Postamble:
";

    #[test]
    fn parses_synctex_and_resolves_inverse_and_forward_search() {
        let index = SyncTexIndex::parse(SAMPLE_SYNCTEX);
        assert!(!index.is_empty());

        // Tap inside page 1 first box (x ~ 72..272 pt, y ~ 90..102 pt)
        let inv = index.inverse_search(1, 120.0, 96.0).expect("should match box");
        assert_eq!(inv.file, "/projects/demo/main.tex");
        assert_eq!(inv.line, 12);

        // Tap near page 1 second box (y ~ 150 pt)
        let inv2 = index.inverse_search(1, 75.0, 150.0).expect("should match x record");
        assert_eq!(inv2.file, "/projects/demo/chapter1.tex");
        assert_eq!(inv2.line, 45);
        assert_eq!(inv2.column, Some(3));

        // Forward search by filename only
        let fwd = index.forward_search("chapter1.tex", 80).expect("should find page 2");
        assert_eq!(fwd.page, 2);
        assert!(fwd.y_pt > 180.0);

        // Forward search falls back to nearest line
        let fwd_near = index.forward_search("main.tex", 14).expect("should find nearest line");
        assert_eq!(fwd_near.page, 1);
    }

    #[test]
    fn loads_gzipped_synctex_file() {
        let path = std::env::temp_dir().join("devsuite_test_sample.synctex.gz");
        {
            let file = File::create(&path).unwrap();
            let mut enc = GzEncoder::new(file, Compression::default());
            enc.write_all(SAMPLE_SYNCTEX.as_bytes()).unwrap();
            enc.finish().unwrap();
        }
        let index = SyncTexIndex::from_file(&path).expect("should read .synctex.gz");
        let _ = std::fs::remove_file(&path);
        assert_eq!(index.forward_search("main.tex", 12).unwrap().page, 1);
    }
}

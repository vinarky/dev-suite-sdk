use ignore::WalkBuilder;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use shared_abi::{SuiteEvent, SuiteEventBus};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyFileMatch {
    pub path: PathBuf,
    pub score: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSearchMatch {
    pub path: PathBuf,
    pub line_number: usize,
    pub line_text: String,
}

pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    let cand_chars: Vec<char> = candidate.to_lowercase().chars().collect();
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in cand_chars.iter().enumerate() {
        if qi < query_chars.len() && ch == query_chars[qi] {
            score += 10;
            if let Some(prev) = prev_match {
                if ci == prev + 1 {
                    score += 15;
                }
            }
            if ci == 0 || matches!(cand_chars[ci - 1], '/' | '\\' | '_' | '-' | '.') {
                score += 12;
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == query_chars.len() {
        Some(score - (cand_chars.len() as i32 / 4))
    } else {
        None
    }
}

pub fn fuzzy_find_files(root: &Path, query: &str, limit: usize) -> Vec<FuzzyFileMatch> {
    let mut matches = Vec::new();
    for entry in WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .build()
        .flatten()
    {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap_or_else(|_| entry.path());
        let rel_str = rel.to_string_lossy();
        if let Some(score) = fuzzy_score(query, &rel_str) {
            matches.push(FuzzyFileMatch {
                path: rel.to_path_buf(),
                score,
            });
        }
    }
    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    matches.truncate(limit);
    matches
}

pub fn search_in_project(root: &Path, query: &str, limit: usize) -> Vec<ProjectSearchMatch> {
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut results = Vec::new();
    for entry in WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .build()
        .flatten()
    {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(file) = File::open(entry.path()) else {
            continue;
        };
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.lines().enumerate() {
            let Ok(line) = line_res else {
                break;
            };
            if line.contains(query) {
                let rel = entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or_else(|_| entry.path())
                    .to_path_buf();
                results.push(ProjectSearchMatch {
                    path: rel,
                    line_number: idx + 1,
                    line_text: line,
                });
                if results.len() >= limit {
                    return results;
                }
            }
        }
    }
    results
}

pub struct WorkspaceWatcher {
    _watcher: RecommendedWatcher,
}

impl WorkspaceWatcher {
    pub fn watch(root: &Path, bus: SuiteEventBus) -> notify::Result<Self> {
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                if matches!(
                    event.kind,
                    EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                ) {
                    for path in event.paths {
                        bus.publish(SuiteEvent::NotifyFileChanged(
                            path.to_string_lossy().into_owned(),
                        ));
                    }
                }
            }
        })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        Ok(Self { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use super::{fuzzy_find_files, fuzzy_score, search_in_project};
    use std::fs;

    #[test]
    fn fuzzy_scorer_prefers_contiguous_and_boundary_matches() {
        let strong = fuzzy_score("edv", "editor_view.kt").unwrap();
        let weak = fuzzy_score("edv", "eeeee_dddd_vvvv.txt").unwrap();
        assert!(strong > weak);
        assert!(fuzzy_score("xyz", "editor_view.kt").is_none());
    }

    #[test]
    fn indexes_files_and_searches_project_respecting_gitignore() {
        let tmp = std::env::temp_dir().join(format!("devsuite_ws_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("src")).unwrap();
        fs::write(tmp.join(".gitignore"), "ignored.log\n").unwrap();
        fs::write(tmp.join("src/main.rs"), "fn main() {\n    println!(\"zed\");\n}\n").unwrap();
        fs::write(tmp.join("ignored.log"), "zed should be ignored\n").unwrap();

        let files = fuzzy_find_files(&tmp, "mnr", 10);
        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("main.rs"));

        let hits = search_in_project(&tmp, "zed", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line_number, 2);

        let _ = fs::remove_dir_all(&tmp);
    }
}

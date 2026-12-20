#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use tree_sitter::{Language, Query};

    fn assets_pack_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../android-libs/sample-ide/src/main/assets/language-packs")
    }

    #[test]
    fn all_bundled_highlight_queries_compile_against_grammars() {
        let packs: [(&str, Language); 13] = [
            ("bash", tree_sitter_bash::LANGUAGE.into()),
            ("bibtex", tree_sitter_bibtex::LANGUAGE.into()),
            ("c", tree_sitter_c::LANGUAGE.into()),
            ("css", tree_sitter_css::LANGUAGE.into()),
            ("html", tree_sitter_html::LANGUAGE.into()),
            ("java", tree_sitter_java::LANGUAGE.into()),
            ("javascript", tree_sitter_javascript::LANGUAGE.into()),
            ("json", tree_sitter_json::LANGUAGE.into()),
            ("latex", unsafe { Language::from_raw(pack_latex::devsuite_tree_sitter_latex() as *const _) }),
            ("python", tree_sitter_python::LANGUAGE.into()),
            ("r", tree_sitter_r::LANGUAGE.into()),
            ("rust", tree_sitter_rust::LANGUAGE.into()),
            ("toml", tree_sitter_toml_ng::LANGUAGE.into()),
        ];

        let base = assets_pack_dir();
        let mut failures = Vec::new();
        for (name, lang) in packs {
            let scm_path = base.join(name).join("highlights.scm");
            let scm = match std::fs::read_to_string(&scm_path) {
                Ok(s) => s,
                Err(err) => {
                    failures.push(format!("{name}: failed to read {}: {err}", scm_path.display()));
                    continue;
                }
            };
            if let Err(err) = Query::new(&lang, &scm) {
                failures.push(format!("{name}: Query::new failed: {err:?}"));
            }
        }

        assert!(
            failures.is_empty(),
            "Invalid highlight.scm queries:\n{}",
            failures.join("\n")
        );
    }
}

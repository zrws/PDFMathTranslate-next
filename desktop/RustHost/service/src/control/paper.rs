//! Per-paper term reuse, compatible with the credential-free Python cache.
//! An unavailable or invalid cache is always a miss, never a failed task.
use super::text;
use crate::files;
use anyhow::{Context, Result, ensure};
use pdfmath_core::jobs;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(super) struct Paper {
    home: PathBuf,
    profile: String,
    pages: String,
    language: String,
}

impl Paper {
    /// Caller has already checked SHA-256 against the actual source file.
    pub(super) fn new(home: &Path, task: &Value) -> Option<Self> {
        let options = &task["options"];
        let snapshot = &options["settings_snapshot"];
        let tr = &snapshot["translation"];
        let sha = text(&task["file_sha256"]);
        if options["auto_term_extraction"] != true
            || !tr.is_object()
            || tr["no_auto_extract_glossary"] == true
            || tr["ignore_cache"] == true
            || !text(&tr["glossaries"]).is_empty()
            || options["glossary_fingerprints"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
            || sha.len() != 64
            || !sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return None;
        }
        let mut pdf = snapshot["pdf"].clone();
        let layout = pdf.as_object_mut()?;
        let pages = layout
            .remove("pages")
            .filter(|v| !text(v).is_empty())
            .unwrap_or_else(|| options["pages"].clone());
        for k in [
            "no_dual",
            "no_mono",
            "dual_translate_first",
            "use_alternating_pages_dual",
            "watermark_output_mode",
            "only_include_translated_page",
        ] {
            layout.remove(k);
        }
        let term = &snapshot["term_extraction_engine_settings"];
        let engine = if term.as_object().is_some_and(|obj| !obj.is_empty()) {
            term
        } else {
            &snapshot["translate_engine_settings"]
        };
        let profile = files::fingerprint(&json!({
            "schema":1,"paper":sha,"from":options["lang_in"],"to":options["lang_out"],
            "engine":engine,"layout":pdf,"min_text_length":tr["min_text_length"],
            "rpc_doclayout":tr["rpc_doclayout"],"prompt":tr["custom_system_prompt"],
        }));
        Some(Self {
            home: home.to_path_buf(),
            profile,
            pages: text(&pages).split_whitespace().collect(),
            language: text(&options["lang_out"]).to_string(),
        })
    }

    fn entry(&self, pages: &str) -> Result<(PathBuf, String)> {
        let key = files::fingerprint(&json!([self.profile, pages]));
        let path = files::owned(
            &self.home,
            &self
                .home
                .join(".cache/pdf2zh/paper-glossaries")
                .join(format!("{key}.json")),
        )?;
        Ok((path, key))
    }

    pub(super) fn restore(&self, id: &str) -> Option<(PathBuf, &'static str)> {
        let cache = |pages: &str| {
            let (path, key) = self.entry(pages).ok()?;
            if path.metadata().ok()?.len() > 16 * 1024 * 1024 {
                return None;
            }
            jobs::restore(&fs::read(path).ok()?, &key, &self.language)
        };
        let (csv, scope) = if let Some(csv) = cache("") {
            (csv, "document")
        } else if !self.pages.is_empty() {
            (cache(&self.pages)?, "selection")
        } else {
            return None;
        };
        let target = files::owned(
            &self.home,
            &self
                .home
                .join("work/outputs")
                .join(id)
                .join("auto_extracted_glossary.csv"),
        )
        .ok()?;
        if target.to_str()?.contains([',', ';']) {
            return None;
        }
        let dir = target.parent()?;
        fs::create_dir_all(dir).ok()?;
        let mut tmp = NamedTempFile::new_in(dir).ok()?;
        tmp.write_all(csv.as_bytes()).ok()?;
        tmp.as_file().sync_all().ok()?;
        tmp.persist_noclobber(&target).ok()?;
        Some((target, scope))
    }

    pub(super) fn remember(&self, output: &Value) -> Result<()> {
        let path = files::owned(&self.home, Path::new(text(&output["path"])))?;
        ensure!(
            path.metadata()?.len() <= 8 * 1024 * 1024,
            "词表超过缓存上限。"
        );
        let csv = fs::read_to_string(path)?;
        ensure!(
            jobs::valid(csv.as_bytes(), &self.language),
            "自动词表格式不正确。"
        );
        let hash = files::digest(csv.as_bytes());
        ensure!(text(&output["sha256"]) == hash, "自动词表内容已改变。");
        let (entry, key) = self.entry(&self.pages)?;
        let mut value = json!({"key":key,"sha256":hash});
        value["csv"] = Value::String(csv);
        fs::create_dir_all(entry.parent().context("词表目录无效。")?)?;
        files::atomic_json(&entry, &value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_csv_round_trips_with_and_without_utf8_bom() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let paper = Paper {
            home: tmp.path().into(),
            profile: "test".into(),
            pages: String::new(),
            language: "zh-CN".into(),
        };
        let path = tmp.path().join("terms.csv");
        for (id, prefix) in [("legacy", ""), ("excel", "\u{feff}")] {
            let csv = format!("{prefix}source,target,tgt_lng\nanalysis,分析,\n");
            fs::write(&path, &csv)?;
            let mut output = files::identity(&path)?;
            output["path"] = json!(path);
            paper.remember(&output)?;
            let (restored, scope) = paper.restore(id).unwrap();
            assert_eq!(scope, "document");
            assert_eq!(fs::read_to_string(restored)?, csv);
        }
        Ok(())
    }

    #[test]
    fn full_terms_preferred_and_output_immutable() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let mut task = json!({"file_sha256":files::digest(b"paper"),"options":{
            "lang_in":"en","lang_out":"zh-CN","auto_term_extraction":true,"settings_snapshot":{
                "translation":{"qps":4},"pdf":{"pages":"1, 3-5","no_dual":false},
                "translate_engine_settings":{"model":"model","api_key":null}
            }
        }});
        let cache = Paper::new(home, &task).unwrap();
        let path = home.join("terms.csv");
        let write = |paper: &Paper, term: &str| -> Result<()> {
            fs::write(
                &path,
                format!("\u{feff}source,target,tgt_lng\r\n{term},速度,zh_CN\r\n"),
            )?;
            let mut meta = files::identity(&path)?;
            meta["path"] = json!(path);
            paper.remember(&meta)
        };
        write(&cache, "partial")?;
        let (previous, scope) = cache.restore("first").unwrap();
        assert_eq!(scope, "selection");
        assert!(cache.restore("first").is_none());
        task["options"]["settings_snapshot"]["pdf"] = json!({"no_dual":true});
        let full = Paper::new(home, &task).unwrap();
        assert!(full.restore("full").is_none());
        write(&full, "document")?;
        assert_eq!(cache.restore("other").unwrap().1, "document");
        assert!(fs::read_to_string(previous)?.contains("partial"));
        let (entry, _) = full.entry("")?;
        files::atomic_json(&entry, &json!({"key":"wrong"}))?;
        assert!(full.restore("bad").is_none());
        task["options"]["settings_snapshot"]["translation"]["ignore_cache"] = json!(true);
        assert!(Paper::new(home, &task).is_none());
        Ok(())
    }
}

//! One import at a time, with the dispatcher free for task cancellation and SSE.
use super::*;

pub(crate) const LIMIT: usize = 500;

fn check_size(existing: usize, added: usize) -> Result<()> {
    let remaining = LIMIT.saturating_sub(existing);
    ensure!(
        added <= remaining,
        "每批最多 {LIMIT} 份，还可添加 {remaining} 份。本次选择的 {added} 份均未导入，请分批选择。"
    );
    Ok(())
}

pub(crate) struct Batch {
    selection: (Value, Value),
    files: Vec<Value>,
    errors: Vec<String>,
}

impl App {
    pub(crate) fn ensure_import_idle(&self) -> Result<()> {
        ensure!(
            self.state["importBusy"] != true,
            "正在导入文档，请稍后再试。"
        );
        Ok(())
    }

    pub(crate) fn begin_import(&mut self, api: Api, paths: Vec<PathBuf>) -> Result<()> {
        self.ensure_import_idle()?;
        check_size(rows(&self.state["files"]).len(), paths.len())?;
        self.state["importBusy"] = json!(true);
        self.state["importTotal"] = json!(paths.len());
        self.state["importDone"] = json!(0);
        self.state["importErrors"] = json!([]);
        let mut batch = Batch {
            selection: (
                self.state["selectedFile"].clone(),
                self.state["selectedTask"].clone(),
            ),
            files: Vec::with_capacity(paths.len()),
            errors: Vec::new(),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            // Stream a single PDF at a time. Only metadata is retained until
            // commit, avoiding repeated copies of the entire pending list.
            for (index, path) in paths.into_iter().enumerate() {
                match api.upload(&path, false).await {
                    Ok(row) => batch.files.push(json!({
                        "id":row["file_id"], "filename":row["filename"],
                        "pages":row["page_count"], "bytes":row["size_bytes"]
                    })),
                    Err(error) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        batch.errors.push(format!("{name}　{error}"));
                    }
                }
                if tx.send(Message::ImportProgress(index + 1)).await.is_err() {
                    return;
                }
            }
            let _ = tx.send(Message::Imported(batch)).await;
        });
        Ok(())
    }

    pub(crate) fn finish_import(&mut self, batch: Batch) {
        let count = batch.files.len();
        let failures = batch.errors.len();
        // Do not steal another preview the user selected during import.
        if let Some(last) = batch.files.last()
            && self.state["selectedFile"] == batch.selection.0
            && self.state["selectedTask"] == batch.selection.1
        {
            self.cancel(false);
            self.state["selectedFile"] = last["id"].clone();
        }
        let files = self.state["files"].as_array_mut().unwrap();
        files.extend(batch.files);
        let total = files.len();
        self.state["importBusy"] = json!(false);
        self.state["importErrors"] = json!(batch.errors);
        self.state["notice"] = json!(format!(
            "本次导入 {count} 份，失败 {failures} 份；待翻译共 {total} 份。"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn progress_does_not_hold_the_dispatcher_or_unlock_other_imports() -> Result<()> {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        // One slot forces the worker to wait for each dispatcher turn.
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut app = App::new(root.clone(), root, tx, Output::new(0));
        // Invalid extensions fail locally without opening files or a socket.
        let api = Api::fixture(String::new());
        app.begin_import(api.clone(), vec!["a.txt".into(), "b.csv".into()])?;
        for index in 1..=2 {
            app.handle(rx.recv().await.unwrap()).await;
            assert_eq!(app.state["importDone"], index);
            assert!(
                app.begin_import(api.clone(), vec!["more.pdf".into()])
                    .is_err()
            );
            app.state["syncState"] = json!("等待服务");
            app.handle(Message::Connected(app.epoch)).await;
            assert_eq!(app.state["syncState"], "进度实时同步");
            assert_eq!(app.state["importBusy"], true);
        }
        app.handle(rx.recv().await.unwrap()).await;
        assert_eq!(app.state["importBusy"], false);
        let errors = rows(&app.state["importErrors"]);
        assert_eq!(errors.len(), 2);
        assert!(text(&errors[0]).starts_with("a.txt") && text(&errors[1]).starts_with("b.csv"));
        Ok(())
    }

    #[test]
    fn the_whole_selection_must_fit_remaining_capacity() {
        assert!(check_size(0, 500).is_ok());
        assert!(check_size(0, 501).is_err());
        assert!(check_size(499, 1).is_ok());
        let error = check_size(499, 2).unwrap_err().to_string();
        assert!(error.contains("还可添加 1 份") && error.contains("2 份均未导入"));
        assert!(check_size(500, 1).is_err());
    }
}

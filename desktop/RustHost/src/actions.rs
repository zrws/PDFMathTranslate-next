use super::*;
use anyhow::bail;
use reqwest::Method;
use state::{destination, mode};
use std::collections::HashSet;
use tasks::{by_id, export_kinds};

impl App {
    // The renderer requests a new page only when the preview identity changes.
    // A repeated click must not turn the existing request into a null reply.
    pub(crate) fn select_input(&mut self, id: Value) {
        if self.state["selectedFile"] != id {
            self.cancel(false);
            self.state["selectedFile"] = id;
        }
    }
    fn select_task(&mut self, id: &Value) {
        if self.state["selectedTask"] != *id {
            if !self.state["selectedFile"].is_string() {
                self.cancel(false);
            }
            self.state["selectedTask"] = id.clone();
        }
    }
    fn remove(&mut self, id: &Value) {
        let files = self.state["files"].as_array_mut().unwrap();
        files.retain(|item| item["id"] != *id);
        if self.state["selectedFile"] == *id {
            self.select_input(self.state["files"][0]["id"].clone());
        }
    }
    fn accepted(&mut self, task: Value) {
        self.select_task(&task["id"]);
        self.tasks.merge(task);
        self.tasks.refresh(&mut self.state);
    }
    async fn cancel_task(&mut self, api: &Api, id: &Value) -> Result<()> {
        // The progress card may refer to a background task. Keep the user's
        // preview, selected outputs and custom save destination untouched.
        let row = by_id(&self.tasks.entries, id).context("此任务已移除。")?;
        if tasks::cancelling(row) || row["status"] == "cancelled" {
            return Ok(());
        }
        ensure!(tasks::can_cancel(row), "当前任务不支持取消。");
        let path = format!("api/tasks/{}/cancel", escape(text(id)));
        let task = api.send(Method::POST, &path, &json!({}), None).await?;
        ensure!(task["id"] == *id, "取消回执与所选任务不一致，请检查队列。");
        self.tasks.merge(task);
        self.tasks.refresh(&mut self.state);
        Ok(())
    }
    fn synchronized(&mut self, op: &Value, task: Value) {
        if op["Kind"] == "create" {
            self.remove(&op["Payload"]["file_id"]);
        }
        self.tasks.merge(task);
    }

    fn check_destination(&mut self, path: &str, interactive: bool) -> Result<()> {
        let id = self.output.id;
        self.locations.approve(path, self.state["defaultDirectory"] == path, |folder| {
            interactive && id != 0 && window::confirm(id, &format!(
                "当前工作区尚未确认以下保存位置。换盘或搬动程序后，原目录可能已属于其他人。\n\n{folder}\n\n是否继续保存并记住此位置？选择“否”会保留文档和待同步记录。"
            ))
        })
    }

    async fn check_pending(
        &mut self,
        api: &Api,
        op: &Value,
        interactive: bool,
        declined: &mut HashSet<String>,
    ) -> Result<()> {
        let target = if op["Kind"] == "export" && locations::needs_task(op) {
            // A completed task can be cleared while its save is pending.
            // Resolve the destination without reimporting the cleared row.
            let endpoint = format!("{}-target", text(&op["Endpoint"]));
            let reply = api
                .send(Method::POST, &endpoint, &op["Payload"], None)
                .await?;
            Some(
                reply["directory"]
                    .as_str()
                    .context("保存位置不可用。")?
                    .to_owned(),
            )
        } else {
            let task = if locations::needs_task(op) {
                let (endpoint, _) = text(&op["Endpoint"])
                    .rsplit_once('/')
                    .context("待同步操作格式错误。")?;
                api.get(endpoint).await?
            } else {
                Value::Null
            };
            locations::pending(op, &task, &self.home, &self.state)?
        };
        if let Some(path) = target {
            // A missing task must not prevent other recoverable operations
            // from being confirmed. Ask at most once per path in this batch.
            if let Err(error) =
                self.check_destination(&path, interactive && !declined.contains(&path))
            {
                declined.insert(path);
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) async fn resume(&mut self, manual: bool) {
        let Ok(api) = self.api() else { return };
        let pending = self.outbox.as_ref().unwrap().pending.clone();
        let mut failures = 0;
        let mut held = 0;
        let mut declined = HashSet::new();
        let mut uncertain = Vec::new();
        for op in pending.as_object().unwrap().values() {
            // Export replay can write immediately, whereas translation
            // receipt lookup never writes a file or sends a provider request.
            let result = if op["Kind"] == "export" {
                if self
                    .check_pending(&api, op, manual, &mut declined)
                    .await
                    .is_err()
                {
                    held += 1;
                    continue;
                }
                self.outbox
                    .as_mut()
                    .unwrap()
                    .replay(&api, op)
                    .await
                    .map(Some)
            } else {
                self.outbox.as_mut().unwrap().reconcile(&api, op).await
            };
            match result {
                Ok(Some(task)) => self.synchronized(op, task),
                Ok(None) => uncertain.push(op),
                Err(_) => failures += 1,
            }
        }
        // Never treat a server error as permission to submit a paid request.
        // Only explicitly absent receipts can be sent again after confirmation.
        if manual && !uncertain.is_empty() {
            let count = uncertain.len();
            let prompt = format!(
                "有 {count} 个翻译请求没有有效回执，可能未送达，也可能已超过 24 小时。\n\n请先核对任务队列和渠道调用记录。重新发送可能再次上传文档内容并重复计费。\n\n要重新发送这 {count} 个请求吗？取消会保留待同步记录。"
            );
            if window::confirm(self.output.id, &prompt) {
                for op in uncertain.drain(..) {
                    if self
                        .check_pending(&api, op, true, &mut declined)
                        .await
                        .is_err()
                    {
                        held += 1;
                        continue;
                    }
                    match self.outbox.as_mut().unwrap().replay(&api, op).await {
                        Ok(task) => self.synchronized(op, task),
                        Err(_) => failures += 1,
                    }
                }
            }
        }
        self.tasks.refresh(&mut self.state);
        if pending.as_object().unwrap().is_empty() {
            if manual {
                self.state["notice"] = json!("没有待同步操作。");
            }
            return;
        }
        self.state["notice"] = if held > 0 {
            let unacknowledged = if uncertain.is_empty() {
                String::new()
            } else {
                format!("另有 {} 个翻译请求无回执，未重发。", uncertain.len())
            };
            json!(format!(
                "仍有 {} 项操作待同步，其中 {held} 项尚未确认保存位置。{unacknowledged}请求已保留，请在设置的「数据与维护」核对并重试，或为已完成的任务另选保存目录。",
                held + failures + uncertain.len()
            ))
        } else if !uncertain.is_empty() {
            json!(format!(
                "仍有 {} 项待同步，其中 {} 个翻译请求没有有效回执，已保留且未重发。请核对任务队列，再到设置的「数据与维护」处理。",
                failures + uncertain.len(),
                uncertain.len()
            ))
        } else if failures > 0 {
            json!(format!(
                "仍有 {failures} 项操作待同步，已保留原请求，请检查服务后重试。"
            ))
        } else {
            json!("待同步操作已恢复，沿用原请求标识。")
        };
    }
    async fn submit(&mut self, api: &Api) -> Result<()> {
        // Only the saved, active channel ID is sent to the controller.
        // Never route a new job to that ID behind an unsaved draft.
        ensure!(
            !state::channel_dirty(&self.state, &self.key),
            "模型渠道有未保存的修改。请先保存或放弃修改，再提交翻译。"
        );
        ensure!(
            !self.saved_options.changed(&self.state),
            "资源、字体或提示词有未保存的修改。请先到设置中保存或还原这些选项。"
        );
        ensure!(
            self.state["selectedFile"].is_string()
                && by_id(rows(&self.state["files"]), &self.state["selectedFile"]).is_some(),
            "请先返回待译文档，确认要提交的文件。"
        );
        ensure!(
            self.state["canSubmit"] == true,
            "请确认文件、语言、资源和输出选项。"
        );
        if self.state["useSourceDirectory"] != true {
            let path = text(destination(&self.state)).to_owned();
            if text(&self.state["taskDirectory"]).trim().is_empty() {
                self.check_destination(&path, true)?;
            } else {
                // A per-batch override was entered in the current window.
                self.locations.approve(&path, false, |_| true)?;
            }
        }
        let s = &self.state;
        let pages = if s["allPages"] == true {
            ""
        } else {
            let range = text(&s["pages"]).trim();
            ensure!(!range.is_empty(), "请输入页码范围，或选择全部页面。");
            range
        };
        let mut payload = json!({"lang_in":s["source"],"lang_out":s["target"],"pages":pages,"no_dual":s["dual"]!=true,
            "no_mono":s["mono"]!=true,"auto_term_extraction":s["autoTerms"] == true && state::can_extract_terms(s),"export_dir":destination(s),
            "auto_export":true,"save_mode":mode(&s["useSourceDirectory"]),"channel_id":s["activeChannelId"],"channel_revision":self.revision});
        state::layout(s, &mut payload);
        ensure!(
            s["imageOcr"] != true || s["ocrReady"] == true,
            "请先在设置中准备 OCR 资源。"
        );
        let batch = rows(&s["files"]).to_owned();
        self.tasks.batch.clear();
        self.state["submitting"] = json!(true);
        self.publish();
        for (i, file) in batch.iter().enumerate() {
            payload["file_id"] = file["id"].clone();
            let result = self
                .outbox
                .as_mut()
                .unwrap()
                .send(api, "create", "api/tasks", payload.clone())
                .await;
            let task = match result {
                Ok(task) => task,
                Err(e) => {
                    // Show every accepted job, including a partial group of ten.
                    self.tasks.refresh(&mut self.state);
                    bail!("已提交 {i}/{} 份，其余文件仍保留。{e}", batch.len());
                }
            };
            if task["options"]["save_mode"] == "source" {
                // This fresh import was verified against its original PDF.
                // A retry later can use the same target in this workspace.
                let _ = self
                    .locations
                    .approve(text(&task["options"]["export_dir"]), false, |_| true);
            }
            self.tasks.batch.insert(text(&task["id"]).to_owned());
            self.remove(&file["id"]);
            self.select_task(&task["id"]);
            self.tasks.merge(task);
            if i % 10 == 9 {
                self.tasks.refresh(&mut self.state);
                self.publish();
            }
        }
        if !batch.len().is_multiple_of(10) {
            self.tasks.refresh(&mut self.state);
        }
        self.state["submitting"] = json!(false);
        self.state["taskDirectory"] = json!("");
        self.state["useSourceDirectory"] = self.state["savedToSource"].clone();
        self.state["notice"] = json!(format!(
            "已加入 {} 份任务。完成后自动保存，可在文档输出查看文件。",
            batch.len()
        ));
        Ok(())
    }
    async fn export(&mut self, api: &Api) -> Result<()> {
        self.tasks.selection(&mut self.state);
        let s = &self.state;
        ensure!(s["canExport"] == true, "请选择已完成的任务和要保存的结果。");
        ensure!(
            s["exportToSource"] == true || !text(&s["exportDirectory"]).trim().is_empty(),
            "请先选择保存目录。"
        );
        let endpoint = format!("api/tasks/{}/export", text(&s["selectedTask"]));
        let body = json!({"directory":s["exportDirectory"],"save_mode":mode(&s["exportToSource"]),"kinds":export_kinds(s)});
        if s["exportToSource"] == true {
            let row = by_id(&self.tasks.entries, &s["selectedTask"]).context("找不到任务。")?;
            let path = text(&row["options"]["source_directory"]).to_owned();
            self.check_destination(&path, true)?;
        } else if s["exportDirectory"] == s["defaultDirectory"] {
            self.check_destination(text(&body["directory"]), true)?;
        } else {
            self.locations
                .approve(text(&body["directory"]), false, |_| true)?;
        }
        let task = self
            .outbox
            .as_mut()
            .unwrap()
            .send(api, "export", &endpoint, body)
            .await?;
        let path = rows(&task["saved_paths"])
            .last()
            .and_then(Value::as_str)
            .context("没有收到已保存文件的路径。")?;
        self.state["notice"] = json!(format!("已保存到 {path}"));
        self.accepted(task);
        Ok(())
    }
    async fn save_dir(&mut self, api: &Api) -> Result<()> {
        let data = json!({"download_dir":self.state["saveDirectory"],"save_mode":mode(&self.state["defaultToSource"])});
        state::prefs(
            &mut self.state,
            &api.send(Method::PUT, "api/prefs", &data, None).await?,
        );
        if data["save_mode"] != "source" {
            self.locations
                .approve(text(&self.state["defaultDirectory"]), true, |_| true)?;
        }
        self.state["notice"] = json!("已保存默认目录和保存方式。");
        Ok(())
    }
    async fn save_settings(&mut self, api: &Api) -> Result<()> {
        let s = &self.state;
        let qps = text(&s["qps"])
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .context("QPS 需为 1–1000 的整数。")?;
        let pool = match text(&s["poolSize"]).trim() {
            "" => Value::Null,
            n => json!(
                n.parse::<u32>()
                    .ok()
                    .filter(|n| (1..=1024).contains(n))
                    .context("并发数应为 1–1024 的整数，留空使用默认值。")?
            ),
        };
        let mut body = json!({"qps":qps,"pool_max_workers":pool,
            "primary_font_family":if s["primaryFont"]=="auto"{""}else{text(&s["primaryFont"])},
            "custom_system_prompt":s["customPrompt"],"resource_tier":s["tier"],"lang_in":s["source"],"lang_out":s["target"],
            "save_mode":mode(&s["defaultToSource"]),"auto_update":s["autoCheckUpdates"]});
        // A routine provider/settings change must not implicitly authorize or
        // even probe an old directory on a different drive or network share.
        let changed = s["saveDirectory"] != s["defaultDirectory"];
        if changed {
            body["download_dir"] = s["saveDirectory"].clone();
        }
        state::layout(s, &mut body);
        state::settings(
            &mut self.state,
            &api.send(Method::PUT, "api/settings", &body, None).await?,
        );
        self.saved_options = state::SavedJobOptions::capture(&self.state);
        state::refresh_prefs(&mut self.state, &api.get("api/prefs").await?);
        if changed {
            self.locations
                .approve(text(&self.state["defaultDirectory"]), true, |_| true)?;
        }
        self.state["notice"] = json!("设置已保存。");
        Ok(())
    }
    async fn channel(&mut self, api: &Api, name: &str) -> Result<()> {
        self.cancel(true);
        let s = &self.state;
        let id = text(&s["selectedChannel"]);
        let (method, path, body) = if matches!(name, "saveChannel" | "saveProfile") {
            let mut draft = state::draft(s, &self.key);
            draft["activate"] = json!(name == "saveChannel");
            (Method::POST, "api/channels".to_owned(), draft)
        } else {
            ensure!(
                by_id(rows(&s["channels"]), &s["selectedChannel"]).is_some(),
                "请先选择渠道。"
            );
            if name == "deleteChannel" {
                (Method::DELETE, format!("api/channels/{id}"), json!({}))
            } else {
                (
                    Method::POST,
                    format!("api/channels/{id}/activate"),
                    json!({}),
                )
            }
        };
        let profiles = api.send(method, &path, &body, None).await?;
        self.revision = state::channels(&mut self.state, &mut self.key, &profiles)?;
        if profiles["saved_id"].is_string() {
            state::select(&mut self.state, &mut self.key, &profiles["saved_id"])?;
        }
        let active = text(&self.state["activeChannelName"]);
        self.state["channelState"] = match name {
            "saveProfile" => json!(format!(
                "已保存「{}」。当前使用「{active}」。",
                text(&self.state["channelName"])
            )),
            "saveChannel" => json!(format!("已保存并使用「{active}」。")),
            "activateChannel" => json!(format!("已切换到「{active}」。")),
            _ => json!("已删除所选渠道。"),
        };
        self.state["notice"] = self.state["channelState"].clone();
        Ok(())
    }
    fn set_glossary(&mut self, mut page: Value, offset: u64, query: &str) -> Result<()> {
        let count = page["rows"].as_array().context("无法读取术语表。")?.len();
        let total = page["total"].as_u64().context("无法读取术语数量。")?;
        ensure!(
            count as u64 <= GLOSSARY_PAGE_SIZE,
            "返回的术语数量超过每页上限。"
        );
        let revision = self.state["glossaryRevision"]
            .as_u64()
            .unwrap_or(0)
            .wrapping_add(1);
        for (i, item) in page["rows"].as_array_mut().unwrap().iter_mut().enumerate() {
            item["rowKey"] = json!(format!("{revision}-{i}"));
        }
        self.state["glossaryRevision"] = json!(revision);
        self.state["glossaryRows"] = page["rows"].take();
        self.state["glossaryOffset"] = json!(offset);
        self.state["glossaryTotal"] = json!(total);
        self.state["glossaryQuery"] = json!(query);
        Ok(())
    }
    async fn load_glossary(&mut self, data: &Value) -> Result<()> {
        let api = self.api()?;
        let q = data["q"]
            .as_str()
            .unwrap_or(text(&self.state["glossaryQuery"]))
            .trim()
            .to_owned();
        ensure!(
            q.chars().count() <= 256,
            "术语搜索内容不能超过 256 个字符。"
        );
        let offset = data["offset"]
            .as_u64()
            .or_else(|| self.state["glossaryOffset"].as_u64())
            .unwrap_or(0);
        let mut offset = offset - offset % GLOSSARY_PAGE_SIZE;
        let url = |i| {
            format!(
                "api/glossary?offset={i}&limit={GLOSSARY_PAGE_SIZE}&q={}",
                escape(&q)
            )
        };
        let mut page = api.get(&url(offset)).await?;
        let total = page["total"].as_u64().unwrap_or(0);
        // Reopen the last available page after the last row of a page was deleted.
        if offset > 0 && offset >= total {
            offset = total.saturating_sub(1) / GLOSSARY_PAGE_SIZE * GLOSSARY_PAGE_SIZE;
            if total != 0 {
                page = api.get(&url(offset)).await?;
            }
        }
        self.set_glossary(page, offset, &q)
    }
    fn confirm_discard(&self, operation: &str) -> Result<()> {
        ensure!(
            self.state["importBusy"] != true,
            "正在导入文档，请等导入结束后再试。"
        );
        if self.unsaved_edits() {
            let question =
                format!("渠道或设置尚未保存。是否放弃修改并{operation}？选择“否”可继续编辑。");
            ensure!(
                self.output.id != 0 && window::confirm(self.output.id, &question),
                "操作已取消，未保存的修改已保留。"
            );
        }
        Ok(())
    }
    async fn command(&mut self, id: u64, name: &str) -> Result<Option<Value>> {
        match name {
            "toggleTheme" => {
                let next = if self.state["dark"] == true {
                    "light"
                } else {
                    "dark"
                };
                state::field(
                    &mut self.state,
                    &mut self.key,
                    &self.home,
                    "theme",
                    &json!(next),
                )?;
            }
            "restart" => {
                ensure!(
                    !self.tasks.active() || self.state["ready"] != true,
                    "请先完成或取消正在翻译的任务。"
                );
                self.confirm_discard("重启翻译服务")?;
                self.initialize().await;
            }
            "checkUpdate" => {
                self.check(id)?;
                if self.updating {
                    return Ok(None);
                }
            }
            "downloadUpdate" => {
                ensure!(!self.updating, "已有更新正在下载。");
                ensure!(self.download.is_none(), "更新已下载，请直接安装。");
                let pkg = self.package.clone().context("请先检查更新。")?;
                let tx = self.tx.clone();
                let home = self.home.clone();
                self.updating = true;
                self.state["canDownloadUpdate"] = json!(false);
                self.state["updateState"] = json!("正在下载更新…");
                tokio::spawn(async move {
                    let result = pkg.download(&home, &tx).await;
                    let _ = tx.send(Message::Downloaded(result)).await;
                });
                // Acknowledge scheduling now. Progress and completion use state events.
            }
            "installUpdate" => {
                ensure!(
                    !self.tasks.active()
                        && self.state["ready"] == true
                        && self.state["syncState"] == "进度实时同步",
                    "请先确认服务已就绪并完成当前任务。"
                );
                let pkg = self.package.as_ref().context("未发现更新。")?;
                let path = self.download.as_ref().context("请先下载更新。")?;
                self.confirm_discard("退出并安装更新")?;
                match pkg.prepare_install(path).await {
                    Ok(update) => self.pending_update = Some(update),
                    Err(e) => {
                        self.state["canInstallUpdate"] = json!(false);
                        self.state["canDownloadUpdate"] = json!(true);
                        self.download = None;
                        bail!("更新未启动，请重新下载。{e}");
                    }
                }
                self.output.emit(json!({"type":"quit"}));
            }
            _ => {
                let api = self.api()?;
                match name {
                    "newChannel" => {
                        self.cancel(true);
                        state::select(&mut self.state, &mut self.key, &Value::Null)?;
                    }
                    "saveProfile" | "saveChannel" | "deleteChannel" | "activateChannel" => {
                        self.channel(&api, name).await?
                    }
                    "testChannel" | "discoverModels" => {
                        self.cancel(true);
                        let models = name == "discoverModels";
                        let mut data = state::draft(&self.state, &self.key);
                        data["action"] = json!(if models { "models" } else { "test" });
                        self.state["channelProbeResult"] = json!(false);
                        self.state["channelState"] = json!(if models {
                            "正在获取模型列表…"
                        } else {
                            "正在发送简短渠道测试请求…"
                        });
                        let tx = self.tx.clone();
                        let handle = tokio::spawn(async move {
                            let result = api
                                .send(Method::POST, "api/channels/probe", &data, None)
                                .await;
                            let _ = tx.send(Message::Probe(id, models, result)).await;
                        });
                        self.probe = Some(Pending { id, handle });
                        return Ok(None);
                    }
                    "clearFiles" => {
                        self.ensure_import_idle()?;
                        self.state["files"] = json!([]);
                        self.select_input(Value::Null);
                    }
                    "saveDirectory" => self.save_dir(&api).await?,
                    "saveSettings" => self.save_settings(&api).await?,
                    "restoreJobOptions" => self.saved_options.restore(&mut self.state),
                    "submit" => self.submit(&api).await?,
                    "export" => self.export(&api).await?,
                    "defaultExport" => {
                        self.state["exportToSource"] = json!(false);
                        self.state["exportDirectory"] = self.state["defaultDirectory"].clone();
                    }
                    "prepareAssets" | "prepareOcr" | "cancelAssets" => {
                        let path = match name {
                            "prepareAssets" => "api/assets/prepare",
                            "prepareOcr" => "api/assets/prepare-ocr",
                            _ => "api/assets/cancel",
                        };
                        state::assets(
                            &mut self.state,
                            &api.send(Method::POST, path, &json!({}), None).await?,
                        );
                    }
                    "moreHistory" => {
                        let cursor = self.tasks.cursor.as_deref().context("没有更多记录。")?;
                        let page = api
                            .get(&format!("api/history?limit=50&cursor={}", escape(cursor)))
                            .await?;
                        for task in rows(&page["history"]) {
                            self.tasks.merge(task.clone());
                        }
                        self.tasks.cursor = page["next_cursor"].as_str().map(String::from);
                        self.tasks.refresh(&mut self.state);
                    }
                    "clearHistory" => {
                        let result = api
                            .send(Method::DELETE, "api/tasks", &json!({}), None)
                            .await?;
                        let kept = result["kept_unsaved"].as_u64().unwrap_or(0);
                        self.state["notice"] = if kept > 0 {
                            json!(format!(
                                "已清理历史，保留了 {kept} 份待保存或部分保存的任务，请在文档输出中另存。"
                            ))
                        } else {
                            json!("已清除终态历史，正在翻译的任务和已保存文件仍保留。")
                        };
                    }
                    "resume" => self.resume(true).await,
                    "dismissPending" => {
                        let outbox = self.outbox.as_mut().unwrap();
                        let count = outbox.pending.as_object().unwrap().len();
                        if count == 0 {
                            self.state["notice"] = json!("没有待同步操作。");
                        } else if window::confirm(
                            self.output.id,
                            &format!(
                                "清除 {count} 条待同步记录？已提交的任务和文件将保留，重复操作会使用新标识。"
                            ),
                        ) {
                            outbox.clear()?;
                            self.state["notice"] = json!("已清除待同步记录。");
                        }
                    }
                    _ => bail!("未知的桌面命令。"),
                }
            }
        }
        Ok(Some(json!({"success":true})))
    }

    pub(crate) async fn dispatch(&mut self, req: Request) -> Result<Option<Value>> {
        let Request {
            id,
            action,
            data,
            files,
            mut preview_stop,
        } = req;
        let ident = &data["id"];
        match action.as_str() {
            "command" => {
                let name = text(&data["name"]);
                // A queued click belongs to the version or channel displayed when it
                // was made, even if a preceding selection has since reached the host.
                match name {
                    "export" => ensure!(
                        !text(ident).is_empty() && ident == &self.state["selectedTask"],
                        "所选结果已变更，请确认版本后重新保存。"
                    ),
                    "deleteChannel" => ensure!(
                        !text(ident).is_empty() && ident == &self.state["selectedChannel"],
                        "所选渠道已变更，请重新确认要删除的渠道。"
                    ),
                    _ => {}
                }
                return self.command(id, name).await;
            }
            "advancedDirty" => {
                ensure!(data["dirty"].is_boolean(), "高级设置状态无效。");
                self.state["advancedDirty"] = data["dirty"].clone();
            }
            "field" => {
                let name = text(&data["field"]);
                if name == "service"
                    && data["confirmed"] != true
                    && state::changing_engine_discards(&self.state, &self.key, &data["value"])
                {
                    return Ok(Some(json!({"confirmSwitch":true})));
                }
                if matches!(
                    name,
                    "service" | "apiKey" | "clearChannelKey" | "channelName" | "baseUrl" | "model"
                ) {
                    self.cancel(true);
                }
                state::field(
                    &mut self.state,
                    &mut self.key,
                    &self.home,
                    name,
                    &data["value"],
                )?;
            }
            "discardCredential" => {
                // The host sees edits before the next batched UI update.
                // Check the draft here as well as in the submit handler.
                if data["leaving"] == true && state::channel_dirty(&self.state, &self.key) {
                    if data["confirmed"] != true {
                        return Ok(Some(json!({"unsaved":true})));
                    }
                    self.cancel(true);
                    let active = self.state["activeChannelId"].clone();
                    state::select(&mut self.state, &mut self.key, &active)?;
                } else {
                    self.cancel(true);
                    state::discard(&mut self.state, &mut self.key);
                }
            }
            "switchChannel" => {
                ensure!(
                    !state::channel_dirty(&self.state, &self.key),
                    "渠道有未保存的修改，请先到渠道管理保存或重新选择。"
                );
                ensure!(
                    ident.is_string() && by_id(rows(&self.state["channels"]), ident).is_some(),
                    "请选择已保存的渠道。"
                );
                let api = self.api()?;
                state::select(&mut self.state, &mut self.key, ident)?;
                self.channel(&api, "activateChannel").await?;
            }
            "selectChannel" => {
                self.cancel(true);
                state::select(&mut self.state, &mut self.key, ident)?;
            }
            "selectFile" | "removeFile" => {
                ensure!(
                    by_id(rows(&self.state["files"]), ident).is_some(),
                    "此文件已移除。"
                );
                if action == "removeFile" {
                    self.ensure_import_idle()?;
                    self.remove(ident);
                } else {
                    self.select_input(ident.clone());
                }
            }
            "loadTaskSource" => {
                self.ensure_import_idle()?;
                let task = by_id(&self.tasks.entries, ident).context("此任务已移除。")?;
                ensure!(tasks::legacy_web(task), "请选择旧 Web 任务。");
                let row = self
                    .api()?
                    .get(&format!("api/tasks/{}/source", escape(text(ident))))
                    .await?;
                let files = rows(&self.state["files"]);
                let exists = by_id(files, &row["file_id"]).is_some();
                ensure!(exists || files.len() < 500, "每批最多导入 500 份文档。");
                ensure!(
                    files.is_empty() || self.state["useSourceDirectory"] != true,
                    "旧 Web 任务没有源目录。请先在工作台选择保存目录，再载入原文。"
                );
                if !exists {
                    self.state["files"].as_array_mut().unwrap().push(json!({
                        "id":row["file_id"],"filename":row["filename"],"pages":row["pages"],
                        "bytes":row["size"],"legacyWeb":true
                    }));
                }
                self.select_input(row["file_id"].clone());
                self.state["useSourceDirectory"] = json!(false);
                self.state["notice"] =
                    json!("已载入旧 Web 原文。请核对当前渠道、页码和保存目录，再开始翻译。");
            }
            "taskAction" if data["name"] == "cancel" => {
                let api = self.api()?;
                self.cancel_task(&api, ident).await?;
            }
            "selectTask" | "previewTask" | "taskAction" => {
                ensure!(
                    by_id(&self.tasks.entries, ident).is_some(),
                    "此任务已移除。"
                );
                if action == "previewTask" {
                    self.select_input(Value::Null);
                }
                self.select_task(ident);
                self.tasks.selection(&mut self.state);
                if action == "taskAction" {
                    let api = self.api()?;
                    let name = text(&data["name"]);
                    let path = format!("api/tasks/{}/{name}", text(ident));
                    let task = match name {
                        "retry" if self.state["canRetry"] == true => {
                            let row = by_id(&self.tasks.entries, ident).context("找不到任务。")?;
                            if row["options"]["auto_export"] == true {
                                let target = text(&row["options"]["export_dir"]).to_owned();
                                self.check_destination(&target, true)?;
                            }
                            self.outbox
                                .as_mut()
                                .unwrap()
                                .send(&api, "retry", &path, json!({}))
                                .await?
                        }
                        _ => bail!("当前任务不支持此操作。"),
                    };
                    self.accepted(task);
                }
            }
            "preview" => {
                // The selection may already have changed during a file dialog
                // or batch import. An abandoned page cannot report a new error.
                if preview_stop.as_mut().is_some_and(|stop| {
                    !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty))
                }) {
                    return Ok(Some(Value::Null));
                }
                let api = self.api()?;
                let url = self.tasks.preview_url(&self.state, &data)?;
                self.cancel(false);
                let tx = self.tx.clone();
                let handle = tokio::spawn(async move {
                    // Closing the request drops the HTTP connection and
                    // releases the renderer, even during a long batch upload.
                    let result = if let Some(stop) = preview_stop {
                        tokio::select! {
                            biased;
                            _ = stop => Ok(Value::Null),
                            result = api.preview(&url) => result,
                        }
                    } else {
                        api.preview(&url).await
                    };
                    let _ = tx.send(Message::Preview(id, result)).await;
                });
                self.preview = Some(Pending { id, handle });
                return Ok(None);
            }
            "readAdvanced" => return Ok(Some(self.advanced_settings().await?)),
            "saveAdvanced" => self.save_advanced(data).await?,
            "modelCalls" => {
                let task = text(&data["taskId"]);
                ensure!(task.len() <= 80, "任务标识过长");
                let cursor = data["before"].as_u64().unwrap_or(0);
                let document = text(&data["document"]);
                ensure!(document.len() <= 80, "文件标识过长");
                let url = format!(
                    "api/model-calls?task_id={}&before={cursor}&failures={}&grouped={}&document={}",
                    escape(task),
                    data["failures"] == true,
                    data["grouped"] == true,
                    escape(document)
                );
                return Ok(Some(self.api()?.get(&url).await?));
            }
            "openFile" => {
                let task = by_id(&self.tasks.entries, &data["task"]).context("找不到任务。")?;
                let path = if let Some(kind) = data["staged"].as_str() {
                    ensure!(
                        task["status"] == "done"
                            && matches!(
                                kind,
                                "dual"
                                    | "mono"
                                    | "dual_no_watermark"
                                    | "mono_no_watermark"
                                    | "glossary"
                            ),
                        "无法打开该版本。"
                    );
                    let path = task["outputs"][kind].as_str().context("暂存文件不可用。")?;
                    storage::validate_output(
                        &self.home,
                        text(&task["id"]),
                        kind,
                        std::path::Path::new(path),
                    )?;
                    path
                } else {
                    let i = data["index"].as_u64().context("未选择结果文件。")? as usize;
                    task["saved_paths"][i].as_str().context("文件已移动。")?
                };
                window::open(
                    self.output.id,
                    std::path::Path::new(path),
                    data["folder"] == true,
                )?;
            }
            "folder" => {
                let api = self.api()?;
                let paths = window::pick(self.output.id, action).await?;
                if let Some(path) = paths.first() {
                    match text(&data["target"]) {
                        "default" => {
                            self.state["defaultToSource"] = json!(false);
                            self.state["saveDirectory"] = json!(path);
                            self.save_dir(&api).await?;
                        }
                        "task" => {
                            self.state["useSourceDirectory"] = json!(false);
                            self.state["taskDirectory"] = json!(path);
                        }
                        "export" => {
                            self.state["exportToSource"] = json!(false);
                            self.state["exportDirectory"] = json!(path);
                        }
                        _ => bail!("未知的目录操作。"),
                    }
                }
            }
            "deleteGlossary" => {
                let entry = rows(&self.state["glossaryRows"])
                    .iter()
                    .find(|r| data["rowKey"].is_string() && r["rowKey"] == data["rowKey"])
                    .context("术语页已更新，请重新选择。")?;
                let source = text(&entry["source"]);
                let file = text(&entry["file"]);
                let offset = self.state["glossaryOffset"].as_u64().unwrap_or(0);
                let url = format!("api/glossary?offset={offset}&limit={GLOSSARY_PAGE_SIZE}");
                let body = json!({"source":source,"file":file});
                let updated = self.api()?.send(Method::DELETE, &url, &body, None).await?;
                if text(&self.state["glossaryQuery"]).is_empty()
                    && (offset == 0 || offset < updated["total"].as_u64().unwrap_or(0))
                {
                    self.set_glossary(updated, offset, "")?;
                } else {
                    self.load_glossary(&Value::Null).await?;
                }
                self.state["notice"] = json!("已移除所选术语。已经提交的任务仍使用当时的术语表。");
            }
            "loadGlossary" => {
                self.load_glossary(&data).await?;
            }
            "browseGlossary" => {
                let api = self.api()?;
                if let Some(path) = window::pick(self.output.id, action).await?.first() {
                    let rows = api.upload(path, true).await?;
                    self.set_glossary(rows, 0, "")?;
                    self.state["notice"] = json!("术语表已导入，后续任务生效。");
                }
            }
            "import" | "browsePdf" => {
                self.ensure_import_idle()?;
                let api = self.api()?;
                let paths = if action == "import" {
                    ensure!(!files.is_empty(), "请通过本地选择器或拖放导入 PDF。");
                    files
                } else {
                    window::pick(self.output.id, action).await?
                };
                if !paths.is_empty() {
                    self.begin_import(api, paths)?;
                }
            }
            _ => bail!("未知的界面操作。"),
        }
        Ok(Some(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Frame;

    fn app() -> App {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let (tx, _) = tokio::sync::mpsc::channel(4);
        App::new(root.clone(), root, tx, Output::new(0))
    }

    fn req(action: &str, data: Value) -> Request {
        Request {
            id: 5,
            action: action.to_owned(),
            data,
            files: vec![],
            preview_stop: None,
        }
    }

    #[tokio::test]
    async fn repeat_selection_preserves_an_in_flight_preview() -> Result<()> {
        let mut app = app();
        let pending = |id| Pending {
            id,
            handle: tokio::spawn(std::future::pending()),
        };
        app.state["files"] = json!([{"id":"a"},{"id":"b"}]);
        app.tasks.merge(json!({"id":"job","status":"done"}));
        app.select_input(json!("a"));
        app.preview = Some(pending(1));
        app.dispatch(req("selectFile", json!({"id":"a"}))).await?;
        app.dispatch(req("selectTask", json!({"id":"job"}))).await?;
        assert_eq!(app.preview.as_ref().unwrap().id, 1);
        assert!(app.output.take().is_empty());
        app.dispatch(req("selectFile", json!({"id":"b"}))).await?;
        assert!(app.preview.is_none());
        let Some(Frame::Message(reply)) = app.output.take().pop_front() else {
            panic!("missing cancellation reply")
        };
        assert_eq!(reply["id"], 1);
        assert!(reply["data"].is_null());
        app.dispatch(req("previewTask", json!({"id":"job"})))
            .await?;
        app.preview = Some(pending(2));
        app.dispatch(req("previewTask", json!({"id":"job"})))
            .await?;
        app.remove(&json!("b"));
        assert_eq!(app.preview.as_ref().unwrap().id, 2);
        app.dispatch(req("selectFile", json!({"id":"a"}))).await?;
        assert!(app.preview.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_a_background_job_keeps_the_preview_and_export_choices() -> Result<()> {
        use std::io::{BufRead, Read, Write};
        let mut app = app();
        app.tasks
            .merge(json!({"id":"shown","status":"done","outputs":{
                "dual":"two.pdf", "mono":"one.pdf"
            }}));
        app.tasks.merge(json!({"id":"other","status":"queued"}));
        app.tasks
            .merge(json!({"id":"busy","status":"running","revision":1}));
        app.select_task(&json!("shown"));
        app.tasks.refresh(&mut app.state);
        app.state["exportDirectory"] = json!("custom");
        app.state["exportDual"] = json!(false);
        app.preview = Some(Pending {
            id: 7,
            handle: tokio::spawn(std::future::pending()),
        });

        let offline = Api::fixture(String::new());
        let busy = json!("busy");
        assert!(app.cancel_task(&offline, &busy).await.is_err());
        assert!(tasks::can_cancel(by_id(&app.tasks.entries, &busy).unwrap()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let api = Api::fixture(format!("http://{}/", listener.local_addr()?));
        let server = std::thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            let mut reader = std::io::BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                ensure!(reader.read_line(&mut headers)? > 0);
            }
            ensure!(headers.starts_with("POST /api/tasks/busy/cancel "));
            let mut body = [0; 2];
            reader.read_exact(&mut body)?;
            ensure!(body == *b"{}");
            let ack =
                json!({"id":"busy","status":"running","cancelling":true,"revision":2}).to_string();
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ack}",
                ack.len()
            )?;
            Ok(())
        });
        app.cancel_task(&api, &busy).await?;
        server.join().unwrap()?;
        assert!(tasks::cancelling(by_id(&app.tasks.entries, &busy).unwrap()));
        // A second click in flight cannot submit another request.
        app.cancel_task(&offline, &busy).await?;
        assert_eq!(
            by_id(&app.tasks.entries, &json!("other")).unwrap()["status"],
            "queued"
        );
        assert_eq!(app.state["selectedTask"], "shown");
        assert_eq!(app.state["exportDestination"], "custom");
        assert_eq!(export_kinds(&app.state), vec!["mono"]);
        assert_eq!(app.preview.as_ref().unwrap().id, 7);
        app.cancel(false);
        Ok(())
    }

    #[tokio::test]
    async fn an_edit_before_the_progress_flush_publishes_consistent_rows_and_controls() {
        let mut app = app();
        app.connected = true;
        app.state["selectedTask"] = json!("job");
        app.tasks
            .merge(json!({"id":"job","status":"running","revision":1}));
        app.tasks.refresh(&mut app.state);
        assert_eq!(app.state["canCancel"], true);
        app.handle(Message::Event(
            0,
            json!({"type":"task.final","event_id":1,"instance_id":"",
                "data":{"id":"job","status":"done","revision":2,"outputs":{"mono":"result.pdf"}}
            }),
        ))
        .await;
        assert!(app.dirty);
        app.handle(Message::Request(req(
            "field",
            json!({"field":"dual","value":false}),
        )))
        .await;
        let Some(Frame::State(view)) = app.output.take().pop_front() else {
            panic!("missing state before acknowledgement")
        };
        assert_eq!(view.fields["canCancel"], false);
        assert_eq!(view.fields["canExport"], true);
        assert_eq!(view.fields["summary"], "0 项进行中 · 1 项历史");
        assert_eq!(view.tasks[0]["status"], "done");
        assert!(!view.busy());
    }
}

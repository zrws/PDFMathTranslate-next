//! Explicitly invoked against a newly created, isolated home and local provider.
use super::*;
use std::{env, fs};
fn req(action: &str, data: Value) -> Request {
    Request {
        id: 1,
        action: action.to_owned(),
        data,
        files: Vec::new(),
        preview_stop: None,
    }
}
impl App {
    async fn test_command(&mut self, cmd: &str) -> Result<()> {
        let mut data = json!({"name":cmd});
        if cmd == "export" {
            data["id"] = self.state["selectedTask"].clone();
        }
        self.dispatch(req("command", data)).await?;
        state::derived(&mut self.state);
        Ok(())
    }
    async fn set(&mut self, name: &str, v: Value) -> Result<()> {
        self.dispatch(req("field", json!({"field":name,"value":v})))
            .await?;
        state::derived(&mut self.state);
        Ok(())
    }
    async fn wait_for(
        &mut self,
        rx: &mut Receiver<Message>,
        condition: impl Fn(&Self) -> bool,
    ) -> Result<()> {
        timeout(Duration::from_secs(420), async {
            while !condition(self) {
                let msg = rx.recv().await.context("lost event stream")?;
                self.handle(msg).await;
            }
            Ok::<(), anyhow::Error>(())
        })
        .await??;
        Ok(())
    }
}

#[tokio::test]
async fn restart_and_update_preserve_unsaved_edits_when_not_confirmed() -> Result<()> {
    let root = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let mut app = App::new(root.clone(), root, tx, Output::new(0));
    app.saved_options = state::SavedJobOptions::capture(&app.state);
    assert!(!app.unsaved_edits());
    app.dispatch(req("advancedDirty", json!({"dirty":true})))
        .await?;
    assert!(
        app.test_command("restart")
            .await
            .unwrap_err()
            .to_string()
            .contains("保留")
    );
    app.dispatch(req("advancedDirty", json!({"dirty":false})))
        .await?;
    assert!(!app.unsaved_edits());
    for (name, value) in [
        ("customPrompt", json!("draft")),
        ("autoCheckUpdates", json!(false)),
        ("defaultToSource", json!(true)),
        ("saveDirectory", json!("draft")),
        ("baseUrl", json!("https://example.test")),
    ] {
        let before = app.state.clone();
        app.state[name] = value;
        assert!(app.unsaved_edits(), "{name}");
        app.state = before;
    }
    app.key = "temporary".into();
    assert!(app.unsaved_edits());
    Ok(())
}

#[tokio::test]
#[ignore = "Requires a packaged runtime, generated PDFs and a local provider. Run tests/native/rust-workflow.py."]
async fn batch() -> Result<()> {
    let root = PathBuf::from(env::var_os("RUST_TEST_PAYLOAD").context("missing test payload")?);
    let sandbox = PathBuf::from(env::var_os("RUST_TEST_DIR").context("missing sandbox")?);
    ensure!(
        sandbox.is_absolute() && sandbox.join("test.marker").is_file(),
        "missing test marker"
    );
    let home = sandbox.join("home");
    ensure!(!home.join("config").exists(), "test must use fresh data");
    let port: u16 = env::var("RUST_TEST_PORT")?.parse()?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(512);
    let replies = Output::new(0);
    let mut app = App::new(root, home.clone(), tx, replies.clone());
    app.start().await?;
    app.wait_for(&mut rx, |a| {
        a.state["assetsReady"] == true && a.state["syncState"] == "进度实时同步"
    })
    .await?;
    assert_eq!(app.state["allPages"], true);
    let old_tier = app.state["tier"].clone();
    app.set(
        "tier",
        if old_tier == "eco" {
            json!("balanced")
        } else {
            json!("eco")
        },
    )
    .await?;
    assert!(
        app.test_command("submit")
            .await
            .unwrap_err()
            .to_string()
            .contains("未保存")
    );
    app.test_command("restoreJobOptions").await?;
    assert_eq!(app.state["tier"], old_tier);
    assert!(!app.saved_options.changed(&app.state));
    for code in ["a", "b"] {
        app.test_command("newChannel").await?;
        app.set("channelName", json!(format!("本地测试 {code}")))
            .await?;
        app.set(
            "baseUrl",
            json!(format!("http://127.0.0.1:{port}/{code}/v1")),
        )
        .await?;
        app.set("apiKey", json!(format!("fixture-{code}"))).await?;
        app.test_command("discoverModels").await?;
        app.wait_for(&mut rx, |a| a.probe.is_none()).await?;
        assert_eq!(
            app.state["model"],
            format!("test-{code}"),
            "{}",
            app.state["channelState"]
        );
        app.test_command("testChannel").await?;
        app.wait_for(&mut rx, |a| a.probe.is_none()).await?;
        assert!(
            text(&app.state["channelState"]).contains("成功"),
            "{}",
            app.state["channelState"]
        );
        let previous = app.state["activeChannelId"].clone();
        app.test_command("saveProfile").await?;
        assert_eq!(app.state["activeChannelId"], previous);
        assert_ne!(app.state["selectedChannel"], previous);
        let stale_delete = json!({"name":"deleteChannel","id":previous});
        let err = app.dispatch(req("command", stale_delete)).await.unwrap_err();
        assert!(err.to_string().contains("所选渠道已变更"));
        app.test_command("activateChannel").await?;
        assert_eq!(app.state["activeModel"], format!("test-{code}"));
        assert!(app.key.is_empty() && !app.state.to_string().contains("fixture-"));
    }
    // Leaving a draft or racing a state patch must not send work using
    // the saved destination or silently delete a newly entered credential.
    let selected = app.state["activeChannelId"].clone();
    assert!(
        app.set("clearChannelKey", json!(true))
            .await
            .unwrap_err()
            .to_string()
            .contains("请先切换")
    );
    assert!(!state::channel_dirty(&app.state, &app.key));
    for (name, value) in [
        ("model", json!("draft-model")),
        ("apiKey", json!("only-in-host")),
    ] {
        app.set(name, value).await?;
        let leave = app
            .dispatch(req("discardCredential", json!({"leaving":true})))
            .await?;
        assert_eq!(leave, Some(json!({"unsaved":true})));
        assert!(!app.state.to_string().contains("only-in-host"));
        assert!(state::channel_dirty(&app.state, &app.key));
        assert!(
            app.test_command("submit")
                .await
                .unwrap_err()
                .to_string()
                .contains("未保存")
        );
        app.dispatch(req(
            "discardCredential",
            json!({"leaving":true, "confirmed":true}),
        ))
        .await?;
        assert_eq!(app.state["selectedChannel"], selected);
        assert_eq!(app.state["model"], app.state["activeModel"]);
        assert!(!state::channel_dirty(&app.state, &app.key));
    }
    let secondary = app.state["activeChannelId"].clone();
    let active = app.state["channels"][1]["id"].clone();
    app.dispatch(req("switchChannel", json!({"id":active})))
        .await?;
    assert_eq!(app.state["activeModel"], "test-a");
    app.set("taskDirectory", json!(sandbox.join("过期目录")))
        .await?;
    app.set("saveDirectory", json!(sandbox.join("自定义译文")))
        .await?;
    app.test_command("saveDirectory").await?;
    assert_eq!(
        app.state["workSaveDestination"],
        json!(sandbox.join("自定义译文"))
    );
    assert_eq!(app.state["taskDirectory"], "");
    app.test_command("saveSettings").await?;
    let info = app
        .dispatch(req("readAdvanced", Value::Null))
        .await?
        .unwrap();
    let options = |values: Value| {
        req(
            "saveAdvanced",
            json!({
                "channel":info["active_channel_id"],"revision":info["active_channel_revision"],"settings":values
            }),
        )
    };
    assert!(
        app.dispatch(options(json!({"api_key":"unrelated"})))
            .await
            .is_err()
    );
    let mut stale = options(json!({"skip_clean":true}));
    stale.data["revision"] = json!(0);
    assert!(app.dispatch(stale).await.is_err());
    assert!(
        app.dispatch(options(
            json!({"rpc_doclayout":"https://user:secret@layout.invalid"})
        ))
        .await
        .is_err()
    );
    app.dispatch(options(json!({
        "rpc_doclayout":"https://layout.invalid/v1",
        "min_text_length":11, "term_service":info["service"], "term_model":"test-a",
        "term_base_url":format!("http://127.0.0.1:{port}/a/v1"), "term_api_key":"fixture-term",
        "max_pages_per_part":33
    })))
    .await?;
    let updated = app.advanced_settings().await?;
    assert_eq!(updated["rpc_doclayout"], "https://layout.invalid/v1");
    assert_eq!(app.state["layoutMode"], "remote");
    assert!(!app.state.to_string().contains("layout.invalid"));
    assert_eq!(updated["min_text_length"], 11);
    assert_eq!(updated["max_pages_per_part"], 33);
    assert_eq!(updated["term_api_key_set"], true);
    assert!(!updated.to_string().contains("fixture-"));
    assert!(!app.state.to_string().contains("fixture-"));
    app.dispatch(options(json!({
        "min_text_length":info["min_text_length"],"max_pages_per_part":info["max_pages_per_part"],
        "term_service":"", "term_api_key":"", "rpc_doclayout":""
    })))
    .await?;
    assert_eq!(app.advanced_settings().await?, info);
    assert_eq!(app.state["layoutMode"], "local");
    app.set("useSourceDirectory", json!(true)).await?;
    app.set("mono", json!(false)).await?;
    let inputs: Vec<PathBuf> = serde_json::from_slice(&fs::read(sandbox.join("inputs.json"))?)?;
    for path in &inputs[..2] {
        let mut request = req("import", Value::Null);
        request.files.push(path.clone());
        app.dispatch(request).await?;
        app.wait_for(&mut rx, |a| a.state["importBusy"] != true)
            .await?;
        assert_eq!(app.state["importErrors"], json!([]));
        let id = app.state["selectedFile"].clone();
        assert_eq!(
            app.state["files"].as_array().unwrap().last().unwrap()["filename"],
            path.file_name().unwrap().to_str().unwrap()
        );
        app.dispatch(req(
            "preview",
            json!({"identity":id,"output":false,"page":1}),
        ))
        .await?;
        app.wait_for(&mut rx, |a| a.preview.is_none()).await?;
        let Some(crate::frames::Frame::Message(r)) = replies.take().pop_back() else {
            panic!("missing preview reply")
        };
        assert_eq!(r["ok"], true, "{}", r["data"]);
        assert!(text(&r["data"]["image"]).starts_with("data:image/png;base64,"));
        assert_eq!(
            r["data"]["pages"],
            app.state["files"].as_array().unwrap().last().unwrap()["pages"]
        );
    }
    state::derived(&mut app.state);
    assert_eq!(app.state["submitLabel"], "翻译全部 2 份");
    app.test_command("submit").await?;
    assert_eq!(app.tasks.entries.len(), 2);
    assert!(app.test_command("restart").await.is_err());
    assert_eq!(app.state["ready"], true);
    let mut progress = false;
    timeout(Duration::from_secs(480), async {
        while app.tasks.active() {
            app.handle(rx.recv().await.unwrap()).await;
            progress |= app.tasks.entries.iter().any(|v| {
                v["status"] == "running" && v["progress"].as_f64().unwrap_or_default() > 0.
            });
        }
    })
    .await?;
    assert!(progress, "no intermediate SSE progress");
    for task in app.tasks.entries.clone() {
        assert_eq!(task["status"], "done", "{}", task["error"]);
        assert_eq!(task["options"]["pages"], "");
        assert_eq!(task["options"]["channel_id"], active);
        assert_eq!(task["outputs"].as_object().unwrap().len(), 1);
        assert!(task["outputs"]["dual"].is_string());
        assert_eq!(
            rows(&task["saved_paths"]).len(),
            1,
            "{}",
            task["export_error"]
        );
        assert!(PathBuf::from(text(&task["saved_paths"][0])).is_file());
        app.dispatch(req("selectTask", json!({"id":task["id"]})))
            .await?;
        assert_eq!(
            app.state["exportDirectory"],
            json!(sandbox.join("自定义译文"))
        );
        app.test_command("defaultExport").await?;
        for data in [json!({"name":"export"}), json!({"name":"export","id":"stale"})] {
            let err = app.dispatch(req("command", data)).await.unwrap_err();
            assert!(err.to_string().contains("所选结果已变更"));
        }
        app.test_command("export").await?;
        app.test_command("export").await?;
        let saved = rows(&tasks::by_id(&app.tasks.entries, &task["id"]).unwrap()["saved_paths"]);
        assert_eq!(saved.len(), 3);
        assert_eq!(
            PathBuf::from(text(&saved[0])).parent(),
            Some(sandbox.join("论文").as_path())
        );
        assert!(PathBuf::from(text(&saved[1])).starts_with(sandbox.join("自定义译文")));
        assert!(text(&saved[2]).ends_with("_双语对照_第2版.pdf"));
    }
    let calls = app
        .dispatch(req(
            "modelCalls",
            json!({"taskId":"","failures":false,"before":0}),
        ))
        .await?
        .unwrap();
    assert!(
        rows(&calls["rows"])
            .iter()
            .any(|r| r["kind"] == "translation")
    );
    assert!(!calls.to_string().contains("fixture-"));
    let count = rows(&calls["rows"]).len();
    app.start().await?;
    app.wait_for(&mut rx, |a| {
        a.state["assetsReady"] == true && a.state["syncState"] == "进度实时同步"
    })
    .await?;
    assert_eq!(app.state["activeModel"], "test-a");
    assert_eq!(
        app.state["saveDirectory"],
        json!(sandbox.join("自定义译文"))
    );
    assert_eq!(app.state["useSourceDirectory"], false);
    assert_eq!(app.tasks.entries.len(), 2);
    // A copied pre-upgrade outbox may still refer to a writable directory
    // on another drive. Startup must leave the operation and its key intact.
    let old = sandbox.join("过期目录");
    let pending = json!({"legacy":{
        "Identity":"legacy","Key":uuid::Uuid::new_v4().to_string(),"Kind":"export",
        "Endpoint":format!("api/tasks/{}/export",text(&app.tasks.entries[0]["id"])),
        "Payload":{"directory":old,"save_mode":"custom","kinds":["dual"]}
    }});
    assert_eq!(app.outbox.as_ref().unwrap().pending, json!({}));
    storage::save(&home.join("ui/operation-outbox.json"), &pending)?;
    app.outbox = Some(Outbox::load(&home)?);
    app.resume(false).await;
    assert!(!old.exists());
    assert_eq!(Outbox::load(&home)?.pending, pending);
    assert!(text(&app.state["notice"]).contains("尚未确认保存位置"));
    app.outbox.as_mut().unwrap().clear()?;
    // Reimport identical bytes after a real service restart, with a fresh file ID.
    let mut elapsed = Vec::new();
    for round in 0..2 {
        if round == 1 {
            app.test_command("restart").await?;
            app.wait_for(&mut rx, |a| {
                a.state["assetsReady"] == true && a.state["syncState"] == "进度实时同步"
            })
            .await?;
        }
        fs::write(sandbox.join("round.txt"), round.to_string())?;
        app.set("autoTerms", json!(true)).await?;
        app.set("useSourceDirectory", json!(false)).await?;
        let mut request = req("import", Value::Null);
        request.files.push(inputs[2].clone());
        app.dispatch(request).await?;
        app.wait_for(&mut rx, |a| a.state["importBusy"] != true)
            .await?;
        assert_eq!(app.state["importErrors"], json!([]));
        state::derived(&mut app.state);
        let start = std::time::Instant::now();
        app.test_command("submit").await?;
        app.wait_for(&mut rx, |a| !a.tasks.active()).await?;
        elapsed.push(start.elapsed().as_millis() as u64);
        // The final SSE event updates the underlying task before the scheduled
        // UI refresh. Wait for its display without adding that delay to timing.
        app.wait_for(&mut rx, |a| !a.dirty).await?;
        let task = &app.tasks.entries[0];
        assert_eq!(task["status"], "done", "{}", task["error"]);
        assert!(
            task["outputs"]["glossary"].is_string(),
            "no CSV for round {round}"
        );
        assert_eq!(task["glossary_reused"] == true, round == 1);
        assert_eq!(app.tasks.table[0]["glossaryReused"], round == 1);
        assert_eq!(
            rows(&task["saved_paths"]).len(),
            2,
            "{}",
            task["export_error"]
        );
        for path in rows(&task["saved_paths"]) {
            let path = PathBuf::from(text(path));
            assert!(path.is_file() && path.starts_with(sandbox.join("自定义译文/含术语论文")));
        }
    }
    let groups = app
        .dispatch(req("modelCalls", json!({"grouped":true})))
        .await?
        .unwrap();
    assert_eq!(
        rows(&groups["groups"]).len(),
        4,
        "three documents and probes"
    );
    let paper = rows(&groups["groups"])
        .iter()
        .find(|g| g["filename"] == "含术语论文.pdf")
        .unwrap();
    // On the second import both term extraction and translation were cached.
    // A task that sent no requests must not inflate the provider log.
    assert_eq!(paper["tasks"], 1);
    let page = app
        .dispatch(req(
            "modelCalls",
            json!({"grouped":true,"document":paper["id"]}),
        ))
        .await?
        .unwrap();
    assert!(!rows(&page["rows"]).is_empty());
    assert!(
        rows(&page["rows"]).iter().all(
            |r| r["filename"] == "含术语论文.pdf" && r["task_id"] != app.tasks.entries[0]["id"]
        )
    );
    // Repeat the same document with different output choices. Verify disk paths,
    // not just the frontend flags, including the next version in each series.
    fs::remove_file(sandbox.join("round.txt"))?;
    app.set("autoTerms", json!(false)).await?;
    app.set("mono", json!(true)).await?;
    for dual in [false, true] {
        app.set("dual", json!(dual)).await?;
        let mut request = req("import", Value::Null);
        request.files.push(inputs[1].clone());
        app.dispatch(request).await?;
        app.wait_for(&mut rx, |a| a.state["importBusy"] != true)
            .await?;
        assert_eq!(app.state["importErrors"], json!([]));
        state::derived(&mut app.state);
        app.test_command("submit").await?;
        app.wait_for(&mut rx, |a| !a.tasks.active()).await?;
        let task = &app.tasks.entries[0];
        assert_eq!(task["status"], "done", "{}", task["error"]);
        assert_eq!(task["outputs"]["dual"].is_string(), dual);
        assert!(task["outputs"]["mono"].is_string());
        let saved = rows(&task["saved_paths"]);
        assert_eq!(saved.len(), if dual { 2 } else { 1 });
        for name in saved {
            let path = PathBuf::from(text(name));
            assert!(path.is_file() && path.starts_with(sandbox.join("自定义译文")));
        }
    }
    {
        // Switching the actual endpoint and model forces another provider call
        // for identical input bytes, independent of output choices.
        app.dispatch(req("switchChannel", json!({"id":secondary})))
            .await?;
        assert_eq!(app.state["activeModel"], "test-b");
        app.set("watermarkMode", json!("both")).await?;
        app.set("mono", json!(false)).await?;
        let mut request = req("import", Value::Null);
        request.files.push(inputs[1].clone());
        app.dispatch(request).await?;
        app.wait_for(&mut rx, |a| a.state["importBusy"] != true)
            .await?;
        assert_eq!(app.state["importErrors"], json!([]));
        state::derived(&mut app.state);
        app.test_command("submit").await?;
        app.wait_for(&mut rx, |a| !a.tasks.active()).await?;
        let task = &app.tasks.entries[0];
        assert_eq!(task["status"], "done", "{}", task["error"]);
        assert_eq!(rows(&task["saved_paths"]).len(), 2);
        assert!(task["outputs"]["mono"].is_null());
        assert!(task["outputs"]["dual"].is_string());
        assert!(task["outputs"]["dual_no_watermark"].is_string());
        let groups = app
            .dispatch(req("modelCalls", json!({"grouped":true})))
            .await?
            .unwrap();
        assert_eq!(rows(&groups["groups"]).len(), 4);
        let filename = inputs[1].file_name().unwrap().to_str().unwrap();
        let paper = rows(&groups["groups"])
            .iter()
            .find(|g| g["filename"] == filename)
            .expect("calls for the repeated paper");
        assert_eq!(paper["tasks"], 2);
        let page = app
            .dispatch(req(
                "modelCalls",
                json!({"grouped":true,"document":paper["id"]}),
            ))
            .await?
            .unwrap();
        let calls = rows(&page["rows"]);
        assert!(calls.iter().all(|r| r["filename"] == filename));
        for model in ["test-a", "test-b"] {
            assert!(
                calls
                    .iter()
                    .any(|r| r["model"] == model && r["kind"] == "translation")
            );
        }
    }
    {
        let table = sandbox.join("查询测试.csv");
        let mut contents = String::from("source,target\n");
        for idx in 0..(2 * GLOSSARY_PAGE_SIZE) {
            contents.push_str(&format!("source-{idx},目标{idx}\n"));
        }
        contents.push_str("../a#b?&%+,目标尾行\n");
        fs::write(&table, contents)?;
        let page = app.api()?.upload(&table, true).await?;
        assert_eq!(rows(&page["rows"]).len(), GLOSSARY_PAGE_SIZE as usize);
        app.dispatch(req(
            "loadGlossary",
            json!({"offset":2*GLOSSARY_PAGE_SIZE, "q":"目标"}),
        ))
        .await?;
        assert_eq!(app.state["glossaryTotal"], 2 * GLOSSARY_PAGE_SIZE + 1);
        let last = app.state["glossaryRows"][0].clone();
        assert_eq!(last["source"], "../a#b?&%+");
        let deletion = json!({"rowKey":last["rowKey"]});
        app.dispatch(req("deleteGlossary", deletion.clone()))
            .await?;
        assert!(app.dispatch(req("deleteGlossary", deletion)).await.is_err());
        assert_eq!(app.state["glossaryOffset"], GLOSSARY_PAGE_SIZE);
        assert_eq!(app.state["glossaryTotal"], 2 * GLOSSARY_PAGE_SIZE);
        assert_eq!(app.state["glossaryQuery"], "目标");
        app.dispatch(req("loadGlossary", json!({"offset":0,"q":"目标尾行"})))
            .await?;
        assert_eq!(app.state["glossaryTotal"], 0);
        assert!(rows(&app.state["glossaryRows"]).is_empty());
    }
    app.events.take().unwrap().abort();
    app.server.take().unwrap().stop().await;
    fs::write(
        sandbox.join("result.json"),
        serde_json::to_vec_pretty(&json!({
            "rust_native":true,"tasks":7,"intermediate_progress":progress,"initial_call_rows":count,"previews":2,
            "glossary_search_and_delete":true,"glossary_reused_after_restart":true,"translation_reused_after_restart":true,"document_across_channels":true,"paper_elapsed_ms":elapsed,
            "channels_tested":2,"channel_reactivated":true,"settings_survived_restart":true,
            "auto_saved_files":11,"manual_exports":4,"document_groups":3,"source_and_custom_exports":15
        }))?,
    )?;
    Ok(())
}

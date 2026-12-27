use super::*;
use reqwest::{Client, RequestBuilder};
use tempfile::TempDir;

const TOKEN: &str = "desktop-session-local-test-only-123456";

#[test]
fn migration_frames_require_explicit_negotiation() -> Result<()> {
    let mut greeting = json!({"token":TOKEN,"downloads":"legacy"});
    assert!(!serde_json::from_value::<Boot>(greeting.clone())?.history_progress);
    greeting["history_progress"] = json!(true);
    assert!(serde_json::from_value::<Boot>(greeting)?.history_progress);
    Ok(())
}

struct Desktop {
    client: Client,
    base: String,
    app: App,
    server: tokio::task::JoinHandle<io::Result<()>>,
    _lock: File,
    _tmp: TempDir,
}
impl Desktop {
    async fn start() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().join("home");
        let lock = own(&home)?;
        assert!(
            own(&home).is_err(),
            "second writer must not acquire the lock"
        );
        settings::recover(&home, &tmp.path().join("legacy"))?;
        let store = Store::open(&home, &tmp.path().join("downloads"))?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let app = App::new(store, Auth::new(port, TOKEN), CancellationToken::new())?;
        let server = tokio::spawn(axum::serve(listener, routes(app.clone())).into_future());
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            client,
            base: format!("http://127.0.0.1:{port}/api"),
            app,
            server,
            _lock: lock,
            _tmp: tmp,
        })
    }
    fn request(&self, method: &str, path: &str) -> RequestBuilder {
        self.client
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(TOKEN)
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.app.stop.cancel();
        self.server.abort();
    }
}

#[tokio::test]
async fn auth_settings_and_sse_reconnect() -> Result<()> {
    let d = Desktop::start().await?;
    let no_auth = d.client.get(format!("{}/health", d.base)).send().await?;
    assert_eq!(no_auth.status(), 401);
    for (k, v) in [
        ("Host", "other.invalid"),
        ("Origin", "https://other.invalid"),
    ] {
        let bad = d.request("GET", "/health").header(k, v).send().await?;
        assert_eq!(bad.status(), 403);
    }
    let health: Value = d
        .request("GET", "/health")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(health["control_ready"], true);
    let ticket: Value = d
        .request("POST", "/auth/ticket")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let url = format!("{}/events?ticket={}", d.base, text(&ticket["ticket"]));
    let mut events = d.client.get(&url).send().await?.error_for_status()?;
    assert_eq!(events.headers()["x-accel-buffering"], "no");
    let initial = events.chunk().await?.context("missing initial frame")?;
    let frame = std::str::from_utf8(&initial)?;
    assert!(frame.contains("event: snapshot"));
    let cursor = frame.lines().next().unwrap().strip_prefix("id: ").unwrap();
    assert!(cursor.starts_with(text(&health["instance_id"])));
    assert_eq!(d.client.get(&url).send().await?.status(), 401);
    drop(events);
    let secret = "secret-do-not-record";
    let prefs=d.request("PUT","/settings").json(&json!({
        "service":"OpenAI","api_key":secret,"model":"test","base_url":"http://127.0.0.1:8000/v1","qps":100
    })).send().await?.error_for_status()?.json::<Value>().await?;
    assert_eq!(prefs["effective_policy"]["api_qps_cap"], 4);
    assert_eq!(prefs["api_key_set"], true);
    assert!(!prefs.to_string().contains(secret));
    let mut resumed = d
        .request("GET", "/events")
        .header("last-event-id", cursor)
        .send()
        .await?
        .error_for_status()?;
    let frame = resumed.chunk().await?.context("missing update frame")?;
    let frame = std::str::from_utf8(&frame)?;
    assert!(frame.contains("event: settings.updated"));
    assert!(!frame.contains(secret) && !frame.contains(TOKEN));
    let invalid = d
        .request("PUT", "/settings")
        .json(&json!({"qps":-1}))
        .send()
        .await?;
    assert_eq!(invalid.status(), 400);
    let settings = d
        .request("GET", "/settings")
        .send()
        .await?
        .json::<Value>()
        .await?;
    assert_eq!(settings["requested_qps"], 100);
    // Older clients only send the destination. Initialize a missing mode
    // once, and preserve the user's explicit choice on later updates.
    let path = d._tmp.path().join("downloads");
    for (data, expected) in [
        (json!({"download_dir":path}), "custom"),
        (json!({"download_dir":path,"save_mode":"source"}), "source"),
        (json!({"download_dir":path}), "source"),
    ] {
        let prefs = d
            .request("PUT", "/prefs")
            .json(&data)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(prefs["save_mode"], expected);
    }
    assert!(!fs::read_to_string(d.app.home.join("config/desktop-state.json"))?.contains(secret));
    Ok(())
}

#[tokio::test]
async fn duplicate_desktop_retry_has_one_child_and_both_receipts() -> Result<()> {
    let d = Desktop::start().await?;
    let file = json!({"filename":"paper.pdf","sha256":"abc","page_count":2});
    let id = {
        let mut store = d.app.store();
        let parent = store.create("create:p", &file, json!({}), None, "unused".into())?;
        let id = text(&parent["id"]);
        store.update(id, json!({"status":"failed"}), true)?;
        id.to_owned()
    };
    // First request already reached the queue before the second click.
    let child = d.app.store().create(
        &format!("retry:{id}:first"),
        &file,
        json!({}),
        Some(&id),
        "unused".into(),
    )?;
    for key in ["second", "third", "second"] {
        let endpoint = format!("/tasks/{id}/retry");
        let reply: Value = d
            .request("POST", &endpoint)
            .header("Idempotency-Key", key)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(reply["id"], child["id"]);
        let receipt: Value = d
            .request("POST", "/task-receipts")
            .header("Idempotency-Key", key)
            .json(&json!({"parent_task_id":id,"payload":{}}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(receipt["task"]["id"], child["id"]);
    }
    assert_eq!(d.app.store().state["tasks"].as_object().unwrap().len(), 2);
    Ok(())
}

#[tokio::test]
async fn desktop_clear_keeps_unsaved_and_partial_outputs_across_restarts() -> Result<()> {
    let d = Desktop::start().await?;
    let folder = d.app.home.join("work/outputs/paper");
    fs::create_dir_all(&folder)?;
    let mut outputs = json!({});
    for (kind, name) in [("dual", "dual.pdf"), ("glossary", "terms.csv")] {
        let path = folder.join(name);
        fs::write(&path, name)?;
        let mut output = files::identity(&path)?;
        output["path"] = json!(path);
        output["output_revision"] = json!(1);
        outputs[kind] = output;
    }
    let task = json!({"id":"paper","filename":"paper.pdf","status":"done","revision":1,
        "outputs":outputs,"saved_paths":[],"export_error":"自动保存失败"});
    {
        let mut store = d.app.store();
        store.state["tasks"]["paper"] = task.clone();
        store.state["tasks"]["failed"] = json!({"id":"failed","status":"failed"});
        for i in 0..55 {
            let id = format!("old{i}");
            let mut old = task.clone();
            old["id"] = json!(id);
            store.state["tasks"][&id] = old;
        }
    }
    let clear = || d.request("DELETE", "/tasks");
    let result: Value = clear().send().await?.error_for_status()?.json().await?;
    assert_eq!(result["kept_unsaved"], 56);
    assert!(d.app.store().state["tasks"].get("failed").is_none());
    let save = |kind: &str| {
        d.request("POST", "/tasks/paper/export").json(
            &json!({"directory":d.app.home.join("downloads"),"save_mode":"custom",
            "kinds":[kind],"export_id":uuid::Uuid::new_v4().to_string()}),
        )
    };
    let partial: Value = save("glossary")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(partial["unsaved_kinds"], json!(["dual"]));
    assert_eq!(partial["stage"], "部分保存");
    let result: Value = clear().send().await?.error_for_status()?.json().await?;
    assert_eq!(result["kept_unsaved"], 56);
    {
        // Simulate an older desktop-state.json where only the receipts
        // carried the mapping from a saved path to the generated file.
        let mut store = d.app.store();
        store.state["tasks"]["paper"]
            .as_object_mut()
            .unwrap()
            .remove("saved_kinds");
        store.persist()?;
        let restored = Store::open(&d.app.home, &d.app.home)?;
        let public = Store::public(&restored.state["tasks"]["paper"]);
        assert_eq!(public["unsaved_kinds"], json!(["dual"]));
        store.state = restored.state;
    }
    let saved: Value = save("dual")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(saved["unsaved_kinds"], json!([]));
    let result: Value = clear().send().await?.error_for_status()?.json().await?;
    assert_eq!(result["kept_unsaved"], 55);
    assert!(d.app.store().state["tasks"].get("paper").is_none());
    Ok(())
}

#[tokio::test]
async fn desktop_pending_receipts_never_submit_missing_or_expired_operations() -> Result<()> {
    let d = Desktop::start().await?;
    assert_eq!(
        d.client
            .post(format!("{}/task-receipts", d.base))
            .json(&json!({}))
            .send()
            .await?
            .status(),
        401
    );
    assert_eq!(
        d.request("POST", "/task-receipts")
            .json(&json!({"payload":{}}))
            .send()
            .await?
            .status(),
        400
    );
    let file = json!({"path":d.app.home.join("work/uploads/12345678__doc.pdf"),
        "filename":"doc.pdf","sha256":"abc","page_count":2});
    let payload = json!({"file_id":"12345678__doc.pdf","pages":"1 - 2"});
    let request = |parent: Option<&str>, values: Value| {
        files::fingerprint(
            &json!({"file_sha256":file["sha256"],"values":values,"parent_task_id":parent}),
        )
    };
    let created = d.app.store().create(
        "create:same",
        &file,
        json!({"settings_snapshot":{"secret":"hidden"}}),
        None,
        request(None, json!({"pages":"1-2"})),
    )?;
    let id = text(&created["id"]);
    let retry = d.app.store().create(
        &format!("retry:{id}:same"),
        &file,
        json!({}),
        Some(id),
        request(Some(id), json!({})),
    )?;
    let receipt = |key: &str, parent: Option<&str>, payload: &Value| {
        d.request("POST", "/task-receipts")
            .header("Idempotency-Key", key)
            .json(&json!({"parent_task_id":parent,"payload":payload}))
    };
    let initial_state = d.app.store().state.clone();
    for (key, parent, body, expected) in [
        ("same", None, payload.clone(), created.clone()),
        ("same", Some(id), json!({}), retry),
        ("same", Some("other"), json!({}), Value::Null),
        ("undelivered", None, payload.clone(), Value::Null),
    ] {
        let reply = receipt(key, parent, &body)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(reply, json!({"task":expected}));
        assert!(!reply.to_string().contains("hidden"));
    }
    let mut changed = payload.clone();
    changed["pages"] = json!("2");
    assert_eq!(receipt("same", None, &changed).send().await?.status(), 409);
    assert_eq!(
        receipt("same", Some("../escape"), &json!({}))
            .send()
            .await?
            .status(),
        400
    );
    assert_eq!(d.app.store().state, initial_state);
    {
        let mut store = d.app.store();
        store.update(id, json!({"status":"cancelled"}), true)?;
        store.clear()?;
    }
    let cleared = receipt("same", None, &payload)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(cleared["task"]["history_cleared"], true);
    assert_eq!(cleared["task"]["status"], "cancelled");
    assert!(d.app.store().state["tasks"].get(id).is_none());
    d.app.store().state["keys"]["create:same"]["ts"] = json!(0);
    let expired_state = d.app.store().state.clone();
    let reply = receipt("same", None, &payload)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(reply, json!({"task":null}));
    assert_eq!(d.app.store().state, expired_state);
    Ok(())
}

#[tokio::test]
async fn replay_cancel_clear_and_reject_bad_uploads() -> Result<()> {
    let d = Desktop::start().await?;
    let file = d.app.home.join("work/uploads/12345678__doc.pdf");
    fs::write(&file, b"%PDF-1.7")?;
    let sha = files::digest(b"%PDF-1.7");
    let payload = json!({"file_id":"12345678__doc.pdf","pages":"1 - 2","lang_out":"zh"});
    let request = files::fingerprint(
        &json!({"file_sha256":sha,"values":{"pages":"1-2","lang_out":"zh-CN"},"parent_task_id":null}),
    );
    let created = d.app.store().create(
        "create:stable",
        &json!({"path":file,"filename":"doc.pdf","sha256":sha,"page_count":2}),
        json!({"settings_snapshot":{"prompt":"frozen"},"credential_fields":[["api_key"]]}),
        None,
        request,
    )?;
    let id = text(&created["id"]);
    let post = |payload: &Value| {
        d.request("POST", "/tasks")
            .header("Idempotency-Key", "stable")
            .json(payload)
    };
    let again = post(&payload)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    assert_eq!(again.as_ref(), serde_json::to_vec(&created)?);
    let mut changed = payload.clone();
    changed["lang_out"] = json!("ja");
    assert_eq!(post(&changed).send().await?.status(), 409);
    assert_eq!(
        d.request("POST", "/tasks")
            .json(&payload)
            .send()
            .await?
            .status(),
        400
    );
    let cancelled = d
        .request("POST", &format!("/tasks/{id}/cancel"))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(cancelled["status"], "cancelled");
    d.request("DELETE", "/tasks")
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(
        d.request("GET", &format!("/tasks/{id}"))
            .send()
            .await?
            .status(),
        404
    );
    assert_eq!(
        post(&payload).send().await?.json::<Value>().await?,
        cancelled
    );
    let bad_part = reqwest::multipart::Part::bytes(b"invalid PDF".as_slice()).file_name("doc.pdf");
    let data = reqwest::multipart::Form::new().part("file", bad_part);
    assert_eq!(
        d.request("POST", "/files")
            .multipart(data)
            .send()
            .await?
            .status(),
        400
    );
    assert_eq!(fs::read_dir(file.parent().unwrap())?.count(), 1);
    assert!(file.is_file());
    Ok(())
}

#[tokio::test]
async fn pending_export_recovers_cleared_python_autosave_without_repushing_history() -> Result<()> {
    let d = Desktop::start().await?;
    let target = d.app.home.join("original");
    let root = d.app.home.join("work/outputs/abc");
    fs::create_dir_all(&root)?;
    let pdf = root.join("dual.pdf");
    fs::write(&pdf, b"%PDF-example")?;
    let mut output = files::identity(&pdf)?;
    output["path"] = json!(pdf);
    output["output_revision"] = json!(1);
    // 800c09e captures this state in Exports.save() before the final
    // Store.update(). Store.clear() copies only revision and saved_paths.
    let archived = json!({"id":"abc","filename":"论文.pdf","revision":8,
        "status":"running","progress":99,"saving":true,"phase":"finalizing",
        "options":{"source_directory":target,"save_mode":"source"},
        "outputs":{"dual":output},"saved_paths":["earlier.pdf"]});
    {
        let mut store = d.app.store();
        store.state["exports"]["prior"] = json!({"task":archived,"files":{}});
        store.state["keys"]["create:expired"] = json!({
            "ts":0,"task_id":"abc","response":{"id":"abc","status":"done"}
        });
        store.state["tasks"]["abc"] = archived.clone();
        assert_eq!(store.retained("abc").unwrap()["status"], "running");
        store.state["tasks"] = json!({});
        assert_eq!(store.retained("abc").unwrap()["status"], "done");
        assert_eq!(store.state["exports"]["prior"]["task"], archived);
        store.state["exports"]["prior"]["task"]["saving"] = json!(false);
        assert_eq!(store.retained("abc").unwrap()["status"], "running");
        store.state["exports"]["prior"]["task"] = archived.clone();
    }
    let body = json!({"directory":d.app.home.join("wrong"),"save_mode":"source",
        "kinds":["dual"],"export_id":uuid::Uuid::new_v4().to_string()});
    let route = "/tasks/abc/export-target";
    assert_eq!(
        d.client
            .post(format!("{}{route}", d.base))
            .json(&body)
            .send()
            .await?
            .status(),
        401
    );
    let before = d.app.store().state.clone();
    let reply = d
        .request("POST", route)
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(reply, json!({"directory":target}));
    assert!(!target.exists());
    assert_eq!(d.app.store().state, before);
    let save = || d.request("POST", "/tasks/abc/export").json(&body);
    let path = target.join("论文_双语对照.pdf");
    for i in 0..3 {
        if i == 2 {
            fs::remove_file(&path)?;
        }
        let task = save()
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(task["history_cleared"], true);
        assert_eq!(task["status"], "done");
        assert_eq!(task["saved_paths"], json!(["earlier.pdf", path]));
        assert_eq!(fs::read(&path)?, b"%PDF-example");
        assert_eq!(fs::read_dir(&target)?.count(), 1);
    }
    assert!(!d.app.home.join("wrong").exists());
    assert_eq!(d.request("GET", "/tasks/abc").send().await?.status(), 404);
    assert_eq!(d.app.store().tasks(), json!([]));
    fs::write(&path, b"different document")?;
    assert_eq!(save().send().await?.status(), 409);
    assert_eq!(fs::read(path)?, b"different document");
    Ok(())
}

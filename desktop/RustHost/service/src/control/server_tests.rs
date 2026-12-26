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

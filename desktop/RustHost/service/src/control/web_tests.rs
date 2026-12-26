use super::*;
use reqwest::{Client, RequestBuilder};
use tempfile::TempDir;

struct Site {
    client: Client,
    addr: String,
    csrf: String,
    app: App,
    browser: Arc<Browser>,
    server: tokio::task::JoinHandle<io::Result<()>>,
    _writer: fs::File,
    _tmp: TempDir,
}
impl Site {
    async fn launch(locked: bool) -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let auth = tmp.path().join("accounts.csv");
        fs::write(&auth, "\u{feff}用户,口令\neditor,test\n")?;
        let home = tmp.path().join("home");
        let lock = server::own(&home)?;
        settings::recover(&home, &tmp.path().join("legacy"))?;
        let store = Store::open(&home, &tmp.path().join("downloads"))?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let app = App::new(
            store,
            Auth::new(port, "not-a-browser-token"),
            CancellationToken::new(),
        )?;
        let mut cfg = settings::defaults();
        let gui = json!({"server_port":0,"auth_file":auth,"disable_gui_sensitive_input":locked,
            "enabled_services":"SiliconFlowFree,OpenAI","disable_config_auto_save":true});
        cfg["gui_settings"] = gui.clone();
        settings::session(&mut app.store(), &cfg)?;
        let browser = Arc::new(Browser::new(&app, &gui)?);
        let csrf = browser.csrf.clone();
        let router = routes(app.clone(), browser.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let client = Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        Ok(Self {
            client,
            addr: format!("http://127.0.0.1:{port}"),
            csrf,
            app,
            browser,
            server,
            _writer: lock,
            _tmp: tmp,
        })
    }
    fn call(&self, method: &str, path: &str) -> RequestBuilder {
        self.client
            .request(method.parse().unwrap(), format!("{}{path}", self.addr))
            .basic_auth("editor", Some("test"))
    }
    fn write(&self, method: &str, path: &str) -> RequestBuilder {
        self.call(method, path)
            .header(CSRF, &self.csrf)
            .header("Origin", &self.addr)
    }
}
impl Drop for Site {
    fn drop(&mut self) {
        self.app.stop.cancel();
        self.server.abort();
    }
}

#[test]
fn malformed_auth_files_never_disable_authentication() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("users");
    assert!(users(&json!(path), false).is_err());
    for value in [
        "",
        "\n",
        "name",
        ",password",
        "name,",
        "bad:user,password",
        "ok,pass\nbad",
    ] {
        fs::write(&path, value)?;
        assert!(users(&json!(path), false).is_err());
    }
    assert!(users(&Value::Null, false)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn legacy_arrays_spill_to_disk_and_long_unicode_deletes_use_json() -> Result<()> {
    let site = Site::launch(false).await?;
    let term = "词".repeat(2600);
    let csv = format!("{term},t\n{}", "short,short term\n".repeat(5000));
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(csv.into_bytes()).file_name("large.csv"),
    );
    let result = site
        .write("POST", "/api/glossary")
        .multipart(form)
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(result.headers()["content-type"], "application/json");
    let bytes = result.bytes().await?;
    assert!(bytes.len() > 128 * 1024);
    let rows: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(rows.as_array().unwrap().len(), 5001);
    assert_eq!(rows[0]["source"], term);
    let get = site
        .call("GET", "/api/glossary")
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(get.bytes().await?, bytes);
    let body = json!({"source":term,"file":"large.csv"});
    assert_eq!(
        site.write("DELETE", "/api/glossary?source=other")
            .json(&body)
            .send()
            .await?
            .status(),
        400
    );
    let result = site
        .write("DELETE", "/api/glossary?offset=0&limit=1")
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(result["total"], 5000);
    assert_eq!(result["rows"][0]["source"], "short");
    assert_eq!(site.app.home.join("tmp").read_dir()?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn glossary_literal_search_and_delete_address_every_term() -> Result<()> {
    let site = Site::launch(false).await?;
    let symbols = [".", "..", "/", "\\", "#", "?", "a/b", "a&b", "+", "%20"];
    let mut csv = String::from("ordinary,普通\n");
    for (i, term) in symbols.iter().enumerate() {
        csv.push_str(&format!("{term},Match{i}\n"));
    }
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(csv.into_bytes()).file_name("terms.csv"),
    );
    let page = site
        .write("POST", "/api/glossary?offset=0&limit=1")
        .multipart(form)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(page["total"], symbols.len() + 1);
    let file = page["rows"][0]["file"].as_str().unwrap();
    for (i, source) in symbols.iter().enumerate() {
        let found = site
            .call("GET", "/api/glossary?limit=1")
            .query(&[("q", format!("mAtch{i}"))])
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(found["total"], 1);
        assert_eq!(found["rows"][0]["source"], *source);
        let page = site
            .write("DELETE", "/api/glossary?offset=0&limit=1")
            .query(&[("source", *source), ("file", file)])
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(page["total"], symbols.len() - i);
    }
    for (length, status) in [(256, 200), (257, 400)] {
        let res = site
            .call("GET", "/api/glossary?limit=1")
            .query(&[("q", "词".repeat(length))])
            .send()
            .await?;
        assert_eq!(res.status(), status);
    }
    let default_page = site
        .call("GET", "/api/glossary?q=ORDINARY")
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(default_page["total"], 1);
    assert_eq!(default_page["rows"][0]["target"], "普通");
    for path in [
        "/api/glossary",
        "/api/glossary?source=",
        "/api/glossary/ordinary?source=other",
    ] {
        assert_eq!(site.write("DELETE", path).send().await?.status(), 400);
    }
    let empty = site
        .write("DELETE", "/api/glossary/ordinary")
        .query(&[("file", file)])
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(empty, json!([]));
    Ok(())
}

#[tokio::test]
async fn challenge_csrf_static_assets_and_no_desktop_privileges() -> Result<()> {
    let site = Site::launch(true).await?;
    let response = site.client.get(&site.addr).send().await?;
    assert_eq!(response.status(), 401);
    assert!(response.headers().contains_key("www-authenticate"));
    let page = site
        .client
        .get(&site.addr)
        .basic_auth("用户", Some("口令"))
        .send()
        .await?
        .error_for_status()?;
    assert!(page.headers().contains_key("content-security-policy"));
    let text = page.text().await?;
    assert!(text.contains(&site.csrf) && !text.contains("not-a-browser-token"));
    assert!(text.contains(r#"<script src="i18n.js"></script>"#));
    assert!(text.contains(r#"name="pdf2zh-language" content="""#));
    for path in [
        "/app.js",
        "/i18n.js",
        "/styles.css",
        "/ui.css",
        "/api/version",
        "/api/settings",
        "/api/glossary",
        "/api/tasks",
        "/api/history?limit=1",
        "/api/assets/status",
    ] {
        site.call("GET", path).send().await?.error_for_status()?;
    }
    for (key, value) in [
        ("host", "other.invalid"),
        ("origin", "https://other.invalid"),
        ("sec-fetch-site", "cross-site"),
    ] {
        assert_eq!(
            site.call("GET", "/api/settings")
                .header(key, value)
                .send()
                .await?
                .status(),
            403
        );
    }
    for path in [
        "/config/desktop-state.json",
        "/api/channels",
        "/api/health",
        "/api/tasks/id/configuration",
    ] {
        assert_eq!(site.call("GET", path).send().await?.status(), 404);
    }
    for path in [
        "/api/export-receipts",
        "/api/task-receipts",
        "/api/tasks/id/export",
        "/api/channels/probe",
    ] {
        assert_eq!(
            site.write("POST", path)
                .json(&json!({}))
                .send()
                .await?
                .status(),
            404
        );
    }
    assert_eq!(
        site.call("DELETE", "/api/tasks").send().await?.status(),
        403
    );
    assert_eq!(
        site.write("PUT", "/api/settings")
            .json(&json!({"api_key":"any"}))
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        site.write("PUT", "/api/settings")
            .json(&json!({"qps":3}))
            .send()
            .await?
            .status(),
        200
    );
    for payload in [
        json!({"download_dir":"/"}),
        json!({"channel":{}}),
        json!({"clitranslator_command":"bad"}),
    ] {
        assert_eq!(
            site.write("PUT", "/api/settings")
                .json(&payload)
                .send()
                .await?
                .status(),
            400
        );
    }
    for payload in [
        json!({"export_dir":"/"}),
        json!({"rpc_doclayout":"https://layout.invalid"}),
        json!({"auto_export":true}),
        json!({"save_mode":"source"}),
    ] {
        assert_eq!(
            site.write("POST", "/api/tasks")
                .json(&payload)
                .send()
                .await?
                .status(),
            400
        );
    }
    let form = reqwest::multipart::Form::new().text("source_path", "/not/an/upload");
    assert_eq!(
        site.write("POST", "/api/files")
            .multipart(form)
            .send()
            .await?
            .status(),
        400
    );
    Ok(())
}

#[tokio::test]
async fn language_preference_is_safe_and_session_scoped() -> Result<()> {
    let site = Site::launch(false).await?;
    let path = site.app.home.join(".config/pdf2zh/ui-prefs.json");
    let before = fs::read(&path).ok();
    for language in ["", "en\" onload=\"alert(1)", "<b>", "zh CN"] {
        assert_eq!(
            site.write("PUT", "/api/prefs")
                .json(&json!({"ui_lang":language}))
                .send()
                .await?
                .status(),
            400
        );
    }
    let prefs = site
        .write("PUT", "/api/prefs")
        .json(&json!({"ui_lang":"zh-TW", "theme":"system"}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(prefs["ui_lang"], "zh-TW");
    let page = site.call("GET", "/").send().await?.text().await?;
    assert!(page.contains(r#"name="pdf2zh-language" content="zh-TW""#));
    assert_eq!(fs::read(&path).ok(), before);
    Ok(())
}

#[tokio::test]
async fn reopening_source_validates_uploaded_copy_and_shows_no_directory() -> Result<()> {
    let site = Site::launch(false).await?;
    let file_id = "1234abcd__source.pdf";
    let path = site.app.home.join("work/uploads").join(file_id);
    fs::write(&path, b"%PDF-1.7")?;
    let mut file = files::identity(&path)?;
    file["filename"] = json!("/private/source.pdf");
    file["file_id"] = json!(file_id);
    file["page_count"] = json!(1);
    file["source_directory"] = json!("/private");
    file["path"] = json!(path);
    files::atomic_json(&path.with_extension("meta.json"), &file)?;
    let task = site
        .app
        .store()
        .create("create:test", &file, json!({}), None, "request".into())?;
    let path_url = format!("/api/tasks/{}/source", text(&task["id"]));
    let info = site
        .call("GET", &path_url)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(
        info,
        json!({"filename":"source.pdf", "file_id":file_id,"size":8, "pages":1})
    );
    fs::write(&path, b"%PDF-2.0")?;
    assert_eq!(site.call("GET", &path_url).send().await?.status(), 409);
    assert_eq!(
        site.call("GET", "/api/tasks/absent/source")
            .send()
            .await?
            .status(),
        404
    );
    Ok(())
}

#[tokio::test]
async fn layout_endpoint_is_editable_locally_and_hidden_when_locked() -> Result<()> {
    const URL: &str = "https://private-layout.invalid/api";
    for locked in [false, true] {
        let site = Site::launch(locked).await?;
        settings::put(&mut site.app.store(), &json!({"rpc_doclayout":URL}))?;
        let cfg = site
            .call("GET", "/api/settings")
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(cfg["rpc_doclayout_enabled"], true);
        assert_eq!(cfg.to_string().contains(URL), !locked);
        if locked {
            assert!(cfg.get("rpc_doclayout").is_none());
        }
        for address in [json!("https://next.invalid"), json!(""), Value::Null] {
            let response = site
                .write("PUT", "/api/settings")
                .json(&json!({"rpc_doclayout":address}))
                .send()
                .await?;
            if locked {
                assert_eq!(response.status(), 403);
                assert_eq!(settings::get(&site.app.store())?["rpc_doclayout"], URL);
            } else {
                let cfg = response.error_for_status()?.json::<Value>().await?;
                assert_eq!(cfg["rpc_doclayout"], address.as_str().unwrap_or_default());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn per_session_settings_and_download_do_not_leak_paths() -> Result<()> {
    let site = Site::launch(false).await?;
    let state = site.app.home.join("config/desktop-state.json");
    let original = fs::read(&state)?;
    let payload = json!({"service":"OpenAI","model":"example","base_url":"http://127.0.0.1:8134/v1",
        "api_key":"sensitive-test-input","qps":3,"resource_tier":"eco"});
    let reply = site
        .write("PUT", "/api/settings")
        .json(&payload)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(reply["api_key_set"], true);
    assert_eq!(reply["services"], json!(["SiliconFlowFree", "OpenAI"]));
    assert!(!reply.to_string().contains("sensitive-test-input"));
    assert_eq!(
        site.write("PUT", "/api/settings")
            .json(&json!({"service":"CLITranslator"}))
            .send()
            .await?
            .status(),
        400
    );
    assert_eq!(fs::read(&state)?, original);
    let task = site.app.store().create(
        "create:web",
        &json!({"filename":"研究.pdf","path":site.app.home.join("secret-source.pdf")}),
        json!({"export_dir":site.app.home.join("private"),"channel_name":"sensitive-provider",
            "formular_font_pattern":"private-pattern","formular_char_pattern":"private-pattern"}),
        None,
        "key".to_owned(),
    )?;
    let id = text(&task["id"]);
    let output = site.app.home.join("work/outputs").join(id).join("copy.pdf");
    files::atomic_bytes(&output, b"%PDF-1.7")?;
    site.app.store().update(
        id,
        json!({
            "status":"done","outputs":{"dual":{"path":output}},"peak_rss_bytes":12582912,
            "layout_cache_hits":4,"skipped_scans":1,"total_seconds":8.5,"extraction_complete":false,
            "token_usage":{"main":{"prompt":2,"total":3,"raw":"private"}}
        }),
        true,
    )?;
    let info = site
        .call("GET", &format!("/api/tasks/{id}"))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(info["outputs"]["dual"], "研究.dual.pdf");
    assert_eq!(info["peak_rss_bytes"], 12582912);
    assert_eq!(info["total_seconds"], 8.5);
    assert_eq!(info["skipped_scans"], 1);
    assert_eq!(info["extraction_complete"], false);
    assert_eq!(info["token_usage"], json!({"main":{"prompt":2,"total":3}}));
    assert!(
        !info.to_string().contains("private")
            && !info.to_string().contains("sensitive")
            && !info.to_string().contains("secret-source")
    );
    let page = site
        .call("GET", "/api/history?limit=1")
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(page["history"][0]["outputs"]["dual"], "研究.dual.pdf");
    assert_eq!(page["history"][0], info);
    assert!(!page.to_string().contains("private") && !page.to_string().contains("sensitive"));
    let pdf = site
        .call("GET", &format!("/api/tasks/{id}/download?kind=dual"))
        .send()
        .await?
        .error_for_status()?;
    assert!(
        pdf.headers()["content-disposition"]
            .to_str()?
            .starts_with("attachment; filename*=UTF-8''")
    );
    assert_eq!(pdf.bytes().await?.as_ref(), b"%PDF-1.7");
    Ok(())
}

#[test]
fn source_package_rejects_links_and_unrelated_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let outside = root.join("private.zip");
    let archive = root.join("licenses/source.zip");
    fs::write(&outside, b"PK\x03\x04private")?;
    assert!(open_source(root).is_err());
    fs::create_dir(root.join("licenses"))?;
    fs::write(&archive, b"not a package")?;
    assert!(open_source(root).is_err());
    fs::remove_file(&archive)?;
    fs::hard_link(&outside, &archive)?;
    assert!(open_source(root).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&archive)?;
        std::os::unix::fs::symlink(&outside, &archive)?;
        assert!(open_source(root).is_err());
        fs::remove_file(&archive)?;
        fs::remove_dir(root.join("licenses"))?;
        fs::rename(&outside, root.join("source.zip"))?;
        std::os::unix::fs::symlink(root, root.join("licenses"))?;
        assert!(open_source(root).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn shared_session_is_private_locked_and_credential_free() -> Result<()> {
    let site = Site::launch(false).await?;
    let tmp = &site._tmp;
    let auth = tmp.path().join("auth-shared.csv");
    let mut gui = json!({"share":true});
    assert!(Browser::new(&site.app, &gui).is_err());
    gui["auth_file"] = json!(auth);
    fs::write(&auth, "user,short")?;
    assert!(Browser::new(&site.app, &gui).is_err());
    fs::write(&auth, "user,local-testing-password")?;
    let mut browser = Browser::new(&site.app, &gui)?;
    assert!(browser.locked && !browser.save);
    let bundle = tmp.path().join("bundle");
    fs::create_dir_all(bundle.join("licenses"))?;
    let archive = b"PK\x03\x04package source";
    fs::write(bundle.join("licenses/source.zip"), archive)?;
    browser.source_root = Some(bundle);
    let target = share::Target::Proxy(PublicOrigin::parse("https://public.test")?);
    let (origin, _) = target.start(0, &site.app.home).await?;
    browser.public = Some(origin);
    let mut raw = settings::get(&site.app.store())?;
    raw["rpc_doclayout_enabled"] = json!(true);
    for key in [
        "rpc_doclayout",
        "api_key",
        "term_api_key",
        "model",
        "custom_system_prompt",
        "base_url",
        "glossaries",
    ] {
        raw[key] = json!("secret");
    }
    let public = browser.settings(raw);
    assert!(public.get("rpc_doclayout").is_none());
    assert_eq!(public["rpc_doclayout_enabled"], true);
    assert!(!public.to_string().contains("secret"));
    assert!(public["shared_session"] == true);
    let csrf = browser.csrf.clone();
    let router = routes(site.app.clone(), Arc::new(browser));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let no_login = site
        .client
        .get(format!("http://{addr}/source.zip"))
        .header("host", "public.test")
        .header("origin", "https://public.test")
        .header("x-forwarded-proto", "https")
        .send()
        .await?;
    assert_eq!(no_login.status(), 401);
    for (method, path, status) in [
        ("GET", "/", 200),
        ("GET", "/source.zip", 200),
        ("GET", "/source.zip?path=private", 404),
        ("GET", "/licenses/source.zip", 404),
        ("GET", "/api/settings", 200),
        ("PUT", "/api/settings", 403),
        ("POST", "/api/assets/prepare", 403),
        ("POST", "/api/reveal", 404),
        ("DELETE", "/api/glossary/foo", 403),
        ("DELETE", "/api/glossary?source=.", 403),
        ("POST", "/api/glossary", 403),
    ] {
        let reply = site
            .client
            .request(method.parse()?, format!("http://{addr}{path}"))
            .header("host", "public.test")
            .header("origin", "https://public.test")
            .header("x-forwarded-proto", "https")
            .header(CSRF, &csrf)
            .basic_auth("user", Some("local-testing-password"))
            .json(&json!({}))
            .send()
            .await?;
        assert_eq!(reply.status(), status);
        if path == "/" {
            assert!(
                reply
                    .text()
                    .await?
                    .contains(r#"href="/source.zip" download="source.zip""#)
            );
        } else if path == "/source.zip" {
            assert_eq!(reply.headers()["content-type"], "application/zip");
            assert_eq!(reply.bytes().await?.as_ref(), archive);
        }
    }
    server.abort();
    fs::write(
        site.app.home.join("config").join("private-test"),
        b"private",
    )?;
    let private = share::private_home(&site.app.home)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(private.path().metadata()?.permissions().mode() & 0o077, 0);
    }
    assert!(!private.path().join("config").exists());
    assert!(!private.path().join("work").exists());
    Ok(())
}

#[tokio::test]
async fn reveal_only_verified_completed_outputs_on_authenticated_local_requests() -> Result<()> {
    let site = Site::launch(false).await?;
    let task = site.app.store().create(
        "create:location",
        &json!({"filename":"论文.pdf"}),
        json!({}),
        None,
        "test-key".into(),
    )?;
    let id = text(&task["id"]);
    let output = site
        .app
        .home
        .join("work/outputs")
        .join(id)
        .join("中文 a & b.pdf");
    files::atomic_bytes(&output, b"%PDF-1.7")?;
    let mut expected = files::identity(&output)?;
    expected["path"] = json!(output);
    site.app
        .store()
        .update(id, json!({"outputs":{"dual":expected}}), true)?;
    let locate = |data: Value| site.write("POST", "/api/reveal").json(&data);
    let payload = json!({"task_id":id,"kind":"dual"});
    assert_eq!(locate(payload.clone()).send().await?.status(), 404);
    site.app
        .store()
        .update(id, json!({"status":"done"}), true)?;
    let commands = &site.browser.locator.as_ref().unwrap().commands;
    for req in [
        site.call("POST", "/api/reveal").header(CSRF, &site.csrf),
        site.call("POST", "/api/reveal")
            .header("origin", &site.addr),
        site.write("POST", "/api/reveal")
            .header("x-forwarded-proto", "https"),
        site.write("POST", "/api/reveal")
            .header("sec-fetch-site", "cross-site"),
    ] {
        assert_eq!(req.json(&payload).send().await?.status(), 403);
    }
    let target = format!("{}/api/reveal", site.addr);
    assert_eq!(
        site.client
            .post(target)
            .header(CSRF, &site.csrf)
            .header("origin", &site.addr)
            .json(&payload)
            .send()
            .await?
            .status(),
        401
    );
    for data in [
        json!({"path":site.app.home.join("config/desktop-state.json")}),
        json!({"task_id":id,"kind":"glossary"}),
        json!({"task_id":id,"kind":"../dual"}),
        json!({"task_id":"unrelated","kind":"dual"}),
        json!({"path":output.parent().unwrap().join("tmp/../中文 a & b.pdf")}),
        json!({"path":output.parent().unwrap()}),
    ] {
        assert_eq!(locate(data).send().await?.status(), 404);
    }
    assert_eq!(
        locate(json!({"task_id":id,"kind":"dual","path":output}))
            .send()
            .await?
            .status(),
        400
    );
    assert!(commands.lock().unwrap().is_empty());
    for data in [payload.clone(), json!({"path":output})] {
        let reply = locate(data)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(reply, json!({"revealed":"论文.dual.pdf"}));
    }
    {
        let observed = commands.lock().unwrap();
        assert_eq!(observed.len(), 2);
        for command in observed.iter() {
            let command = command.as_std();
            let args: Vec<_> = command.get_args().collect();
            assert!(Path::new(command.get_program()).is_absolute());
            #[cfg(windows)]
            {
                assert!(Path::new(command.get_program()).ends_with("explorer.exe"));
                assert_eq!(
                    args,
                    vec![std::ffi::OsStr::new("/select,"), output.as_os_str()]
                );
            }
            #[cfg(not(windows))]
            {
                let executable = if cfg!(target_os = "macos") {
                    "/usr/bin/open"
                } else {
                    "/usr/bin/xdg-open"
                };
                assert_eq!(command.get_program(), executable);
                assert_eq!(args, vec![output.parent().unwrap().as_os_str()]);
            }
            assert!(
                command
                    .get_envs()
                    .all(|(key, _)| !key.to_string_lossy().starts_with("PDF2ZH"))
            );
        }
    }
    fs::write(&output, b"%PDF-1.5")?;
    assert_eq!(locate(payload.clone()).send().await?.status(), 409);
    fs::remove_file(&output)?;
    assert_eq!(locate(payload.clone()).send().await?.status(), 404);
    #[cfg(unix)]
    {
        let copy = site._tmp.path().join("other.pdf");
        fs::write(&copy, b"%PDF-1.7")?;
        std::os::unix::fs::symlink(copy, &output)?;
        assert_eq!(locate(payload.clone()).send().await?.status(), 404);
        fs::remove_file(&output)?;
    }
    files::atomic_bytes(&output, b"%PDF-1.7")?;
    site.app.store().clear()?;
    assert_eq!(locate(payload).send().await?.status(), 404);
    assert_eq!(commands.lock().unwrap().len(), 2);
    Ok(())
}

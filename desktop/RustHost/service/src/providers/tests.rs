//! All network tests use loopback only, including providers with fixed URLs.
use std::{
    net::TcpListener,
    sync::{atomic::AtomicUsize, mpsc::Receiver},
    thread,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, Response, Uri},
};
use tempfile::TempDir;
use tokio::sync::oneshot;

use super::*;

struct Captured {
    uri: Uri,
    headers: HeaderMap,
    data: String,
    at: Instant,
}

impl Captured {
    fn json(&self) -> Value {
        serde_json::from_str(&self.data).unwrap()
    }
}

struct Mock {
    base: String,
    seen: Receiver<Captured>,
    stop: Option<oneshot::Sender<()>>,
    server: Option<thread::JoinHandle<()>>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.server.take().unwrap().join().unwrap();
    }
}

fn response(status: u16, text: impl Into<Body>) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(text.into())
        .unwrap()
}

fn completion(text: &str) -> String {
    json!({"choices":[{"message":{"content":text}}],
           "usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10,"prompt_tokens_details":{"cached_tokens":2}}}).to_string()
}

impl Mock {
    fn new(handler: impl Fn(usize, &Captured) -> Response<Body> + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let (tx, seen) = mpsc::channel();
        let (stop, done) = oneshot::channel::<()>();
        let server = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let handler = Arc::new(handler);
                let index = Arc::new(AtomicUsize::new(0));
                let router = Router::new().fallback(move |req: Request| {
                    let (handler, tx, index) =
                        (Arc::clone(&handler), tx.clone(), Arc::clone(&index));
                    async move {
                        let (parts, body) = req.into_parts();
                        let data = to_bytes(body, MAX_REPLY_BYTES).await.unwrap();
                        let req = Captured {
                            uri: parts.uri,
                            headers: parts.headers,
                            data: String::from_utf8(data.to_vec()).unwrap(),
                            at: Instant::now(),
                        };
                        let reply = handler(index.fetch_add(1, Ordering::SeqCst), &req);
                        let _ = tx.send(req);
                        reply
                    }
                });
                tokio::select! {
                    _ = done => {},
                    result = axum::serve(listener,router).into_future() => result.unwrap(),
                }
            });
        });
        Self {
            base,
            seen,
            stop: Some(stop),
            server: Some(server),
        }
    }

    fn answer(text: &str) -> Self {
        let reply = text.to_owned();
        Self::new(move |_, _| response(200, reply.clone()))
    }

    fn next(&self) -> Captured {
        self.seen.recv_timeout(Duration::from_secs(3)).unwrap()
    }

    fn redirect(&self, backend: &mut Backend) -> String {
        assert!(backend.terms.is_none());
        let channel = Arc::get_mut(&mut backend.main).unwrap();
        let Transport::Http(net) = &mut channel.transport else {
            panic!()
        };
        net.loopback(&self.base)
    }

    fn openai(&self) -> Value {
        settings(
            json!({"translate_engine_type":"OpenAI","openai_base_url":self.base,
           "openai_api_key":"secret-test-key","openai_model":"test-model"}),
        )
    }
}

fn settings(detail: Value) -> Value {
    json!({"translation":{"lang_in":"en","lang_out":"zh-CN","qps":1000,"no_auto_extract_glossary":true,"ignore_cache":true},
           "translate_engine_settings":detail})
}

fn backend(settings: &Value) -> (Backend, Receiver<Value>) {
    backend_at(settings, &json!({}), Path::new("/"))
}

fn backend_at(settings: &Value, policy: &Value, home: &Path) -> (Backend, Receiver<Value>) {
    let (sender, receiver) = mpsc::channel();
    let emit = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let backend = Backend::new(
        settings,
        policy,
        emit,
        Arc::new(AtomicBool::new(false)),
        home,
    )
    .unwrap();
    (backend, receiver)
}

#[test]
fn every_desktop_and_cli_profile_builds_a_worker_without_a_probe() {
    let defaults = crate::settings::defaults();
    let services = crate::settings::services();
    assert_eq!(services.len(), 24);
    for service in services {
        let flag = service.to_ascii_lowercase();
        let section = format!("{flag}_detail");
        let mut partial = json!({});
        partial[flag] = json!(true);
        for (key, default) in defaults[&section].as_object().into_iter().flatten() {
            if key.ends_with("_key") || key.ends_with("_apikey") || key.ends_with("_secret_id") {
                partial[&section][key] = json!("dummy-test-credential");
            } else if default.is_null() && (key.ends_with("_url") || key.ends_with("_host")) {
                partial[&section][key] = json!("http://127.0.0.1:7711");
            } else if key == "clitranslator_command" {
                partial[&section][key] = json!("test-cmd --flag");
            }
        }
        let mut model =
            crate::settings::model(&partial).unwrap_or_else(|error| panic!("{service}: {error}"));
        let details = &model["translate_engine_settings"];
        assert_eq!(details["translate_engine_type"], service);
        let expects_prompt = details["support_llm"] == "yes";
        model["translation"]["ignore_cache"] = json!(true);
        let (adapter, events) = backend(&model);
        assert_eq!(adapter.supports_prompt(), expects_prompt, "{service}");
        assert!(
            events.try_recv().is_err(),
            "{service} made an unexpected call"
        );
    }
}

#[test]
fn nine_openai_profiles_use_their_original_hosts_and_models() {
    for (service, key, expected) in [
        ("OpenAI", "openai_api_key", "https://api.openai.com/v1"),
        (
            "AliyunDashScope",
            "aliyun_dashscope_api_key",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
        ),
        (
            "DeepSeek",
            "deepseek_api_key",
            "https://api.deepseek.com/v1",
        ),
        (
            "ModelScope",
            "modelscope_api_key",
            "https://api-inference.modelscope.cn/v1",
        ),
        (
            "Zhipu",
            "zhipu_api_key",
            "https://open.bigmodel.cn/api/paas/v4",
        ),
        (
            "Gemini",
            "gemini_api_key",
            "https://generativelanguage.googleapis.com/v1beta/openai",
        ),
        ("Grok", "grok_api_key", "https://api.x.ai/v1"),
        ("Groq", "groq_api_key", "https://api.groq.com/openai/v1"),
        (
            "OpenAICompatible",
            "openai_compatible_api_key",
            "https://example.invalid/endpoint",
        ),
    ] {
        let server = Mock::answer(&completion("<think>reasoning</think> 你好 "));
        let mut detail = json!({"translate_engine_type":service,key:"secret-test-key"});
        if service == "OpenAICompatible" {
            detail["openai_compatible_base_url"] =
                json!("https://example.invalid/endpoint/chat/completions/");
        }
        let (mut adapter, events) = backend(&settings(detail));
        let original = server.redirect(&mut adapter);
        assert_eq!(original, format!("{expected}/chat/completions"));
        assert!(adapter.supports_prompt());
        assert_eq!(adapter.translate("hello", false).unwrap(), "你好");
        let req = server.next();
        assert_eq!(req.headers["authorization"], "Bearer secret-test-key");
        let data = req.json();
        assert!(
            data["messages"][0]["content"]
                .as_str()
                .unwrap()
                .ends_with("\n\nhello")
        );
        let event = events.try_recv().unwrap();
        assert_eq!(event["model"], data["model"]);
        assert_eq!(event["status"], "ok");
        assert_eq!(event["input_tokens"], 7);
        assert_eq!(event["output_tokens"], 3);
        assert!(!event.to_string().contains("secret-test-key"));
        let usage = adapter.token_usage();
        assert_eq!(
            (usage.prompt, usage.completion, usage.total, usage.cached),
            (7, 3, 10, 2)
        );
    }
}

#[test]
fn distinct_term_channel_prompt_options_and_call_records() {
    let body = Mock::answer(&completion("translated"));
    let terms =
        Mock::answer(r#"{"message":{"content":"[]"},"prompt_eval_count":6,"eval_count":1}"#);
    let mut config = body.openai();
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    config["translation"]["custom_system_prompt"] = json!("  Custom  ");
    config["translate_engine_settings"]["openai_send_temprature"] = json!(true);
    config["translate_engine_settings"]["openai_temperature"] = json!("0.17");
    config["translate_engine_settings"]["openai_enable_json_mode"] = json!(true);
    config["term_extraction_engine_settings"] = json!({"translate_engine_type":"Ollama","ollama_host":terms.base,"ollama_model":"term-model","num_predict":12});
    let (adapter, events) = backend(&config);
    assert_eq!(
        adapter
            .llm_translate_messages(Some("Prefix"), "body", false, true)
            .unwrap(),
        "translated"
    );
    assert_eq!(adapter.llm_translate_terms("extract", false).unwrap(), "[]");
    let req = body.next().json();
    assert_eq!(
        req["messages"],
        json!([{"role":"system","content":"Custom\n\nPrefix"},{"role":"user","content":"body"}])
    );
    assert_eq!(req["temperature"], json!(0.17));
    assert_eq!(req["response_format"]["type"], "json_object");
    let term = terms.next();
    assert_eq!(term.uri.path(), "/api/chat");
    assert!(!term.headers.contains_key("authorization"));
    let req = term.json();
    assert_eq!(
        req["messages"],
        json!([{"role":"user","content":"extract"}])
    );
    assert_eq!(req["options"]["num_predict"], 35);
    assert_eq!(req["model"], "term-model");
    let body = events.try_recv().unwrap();
    let terms = events.try_recv().unwrap();
    assert_eq!(body["kind"], "translation");
    assert_eq!(terms["kind"], "terminology");
    assert_eq!(terms["model"], "term-model");
    assert_eq!(terms["input_tokens"], 6);
    assert_eq!(terms["output_tokens"], 1);
}

#[test]
fn deepseek_thinking_and_fast_mode_match_model_capabilities() {
    let server = Mock::answer(&completion("ok"));
    for (model, mode) in [
        ("deepseek-v4-pro", "enabled"),
        ("deepseek-v4-flash", "disabled"),
        ("deepseek-chat", "enabled"),
        ("deepseek-v4-flash", ""),
    ] {
        let config = settings(
            json!({"translate_engine_type":"DeepSeek","deepseek_api_key":"test",
            "deepseek_model":model,"deepseek_thinking_mode":mode,"deepseek_reasoning_effort":"max"}),
        );
        let (mut adapter, _) = backend(&config);
        server.redirect(&mut adapter);
        adapter.llm_translate("body", false, false).unwrap();
        let req = server.next().json();
        if model.starts_with("deepseek-v4-") && !mode.is_empty() {
            assert_eq!(req["thinking"]["type"], mode);
            assert_eq!(req["reasoning_effort"] == "max", mode == "enabled");
            adapter.llm_translate_fast("brief", false, false).unwrap();
            let fast = server.next().json();
            assert_eq!(fast["thinking"]["type"], "disabled");
            assert!(fast.get("reasoning_effort").is_none());
        } else {
            assert!(req.get("thinking").is_none());
            assert!(req.get("reasoning_effort").is_none());
        }
    }
}

#[test]
fn azure_openai_siliconflow_and_xinference() {
    let server = Mock::answer(&completion("ok"));
    let config = settings(json!({"translate_engine_type":"AzureOpenAI",
        "azure_openai_base_url":format!("{}/proxy",server.base), "azure_openai_model":"deployment one",
        "azure_openai_api_key":"azure-key","azure_openai_api_version":"2025-01-01"}));
    let (adapter, _) = backend(&config);
    adapter.llm_translate("hello", false, false).unwrap();
    let req = server.next();
    assert_eq!(
        req.uri.to_string(),
        "/proxy/openai/deployments/deployment%20one/chat/completions?api-version=2025-01-01"
    );
    assert_eq!(req.headers["api-key"], "azure-key");
    assert!(!req.headers.contains_key("authorization"));
    assert_eq!(req.json()["temperature"], 0);

    let config = settings(json!({"translate_engine_type":"SiliconFlow",
        "siliconflow_base_url":server.base,"siliconflow_send_enable_thinking_param":true,
        "siliconflow_enable_thinking":false,"siliconflow_api_key":"silicon-key","siliconflow_enable_json_mode":true}));
    let (adapter, _) = backend(&config);
    adapter.llm_translate("hello", false, true).unwrap();
    let body = server.next().json();
    assert_eq!(body["enable_thinking"], false);
    assert_eq!(body["response_format"]["type"], "json_object");

    let server = Mock::new(|i, _| {
        if i == 0 {
            response(404, "not loaded")
        } else {
            response(200, completion("ok<end_of_turn>"))
        }
    });
    let config = settings(
        json!({"translate_engine_type":"Xinference","xinference_host":server.base,
        "xinference_model":"A; B"}),
    );
    let (adapter, events) = backend(&config);
    assert_eq!(adapter.llm_translate("hello", false, false).unwrap(), "ok");
    for model in ["A", "B"] {
        let req = server.next();
        assert_eq!(req.uri.path(), "/v1/chat/completions");
        assert_eq!(req.json()["model"], model);
        assert_eq!(events.try_recv().unwrap()["model"], model);
    }
}

#[test]
fn free_proxy_discovers_healthy_server_once_and_forwards_json_option() {
    let server = Mock::new(|_, req| match req.uri.path() {
        "/chatproxy/check" => response(503, "unavailable"),
        "/backup/check" => response(200, r#"{"status":"ok"}"#),
        "/backup/config" => response(200, r#"{"status":"ok","qps":20,"max_pool_size":1}"#),
        "/backup" => response(200, r#"{"content":"<think>reasoning</think> ok"}"#),
        _ => response(404, "unexpected"),
    });
    let mut config = settings(
        json!({"translate_engine_type":"SiliconFlowFree","siliconflow_free_enable_json_mode":true}),
    );
    config["translation"]["custom_system_prompt"] = json!("custom");
    let (mut adapter, events) = backend(&config);
    server.redirect(&mut adapter);
    assert_eq!(adapter.llm_translate("first", false, true).unwrap(), "ok");
    let (interval, maximum, first_next) = adapter.budget.gate(None);
    assert_eq!(interval, Duration::from_millis(50));
    assert_eq!(maximum, 1);
    assert_eq!(adapter.llm_translate("second", false, false).unwrap(), "ok");
    // At 20 QPS the next slot must advance by at least 50 ms. Measure the
    // reservations, since a delayed first HTTP handler can see both posts
    // close together even when the client respected the full interval.
    let (_, _, second_next) = adapter.budget.gate(None);
    assert!(second_next >= first_next + interval);
    let requests: Vec<_> = server.seen.try_iter().collect();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.uri.path() == "/backup/config")
            .count(),
        1
    );
    let posts: Vec<_> = requests
        .iter()
        .filter(|r| r.uri.path() == "/backup")
        .collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(
        posts[0].json(),
        json!({"text":"custom\n\nfirst","requestJsonMode":true})
    );
    assert_eq!(posts[1].json(), json!({"text":"custom\n\nsecond"}));
    assert_eq!(events.try_iter().count(), 2);
}

#[test]
fn deepl_latin_american_spanish_survives_validation_and_dispatch() {
    let mut config =
        settings(json!({"translate_engine_type":"DeepL","deepl_auth_key":"sample:fx"}));
    config["translation"]["lang_out"] = json!("ES-419");
    crate::settings::validate_model(&mut config).unwrap();
    assert_eq!(config["translation"]["lang_out"], "es-419");
    let server = Mock::answer(r#"{"translations":[{"text":"Hola"}]}"#);
    let (mut adapter, _) = backend(&config);
    server.redirect(&mut adapter);
    assert_eq!(adapter.translate("Hello", false).unwrap(), "Hola");
    assert_eq!(server.next().json()["target_lang"], "ES-419");

    for invalid in ["es-41", "es-999", "es-419-"] {
        config["translation"]["lang_out"] = json!(invalid);
        assert!(crate::settings::validate_model(&mut config).is_err());
    }
}

#[test]
fn machine_translation_wire_contracts() {
    let server = Mock::answer(&completion("你好"));
    let (adapter, _) = backend(&settings(json!({
        "translate_engine_type":"QwenMt","qwenmt_api_key":"q-key","qwenmt_base_url":server.base,"ali_domains":"optics"
    })));
    assert!(!adapter.supports_prompt());
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next().json();
    assert_eq!(
        req["translation_options"],
        json!({"source_lang":"English","target_lang":"Chinese","domains":"optics"})
    );
    assert_eq!(req["messages"][0]["content"], "Hello");

    let server = Mock::answer(r#"[{"translations":[{"text":"你好"}]}]"#);
    let (adapter, _) = backend(&settings(
        json!({"translate_engine_type":"Azure","azure_endpoint":server.base,"azure_api_key":"a-key"}),
    ));
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next();
    assert_eq!(
        req.uri.to_string(),
        "/translate?api-version=3.0&to=zh-Hans&from=en"
    );
    assert_eq!(req.headers["ocp-apim-subscription-key"], "a-key");
    assert_eq!(req.headers["ocp-apim-subscription-region"], "chinaeast2");
    assert_eq!(req.json(), json!([{"Text":"Hello"}]));

    let server = Mock::answer(r#"{"translations":[{"text":"你好"}]}"#);
    let mut config =
        settings(json!({"translate_engine_type":"DeepL","deepl_auth_key":"sample:fx"}));
    config["translation"]["lang_in"] = json!("auto");
    config["translation"]["lang_out"] = json!("zh-HK");
    let (mut adapter, _) = backend(&config);
    assert_eq!(
        server.redirect(&mut adapter),
        "https://api-free.deepl.com/v2/translate"
    );
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next();
    assert_eq!(req.headers["authorization"], "DeepL-Auth-Key sample:fx");
    assert_eq!(
        req.json(),
        json!({"text":["Hello"],"target_lang":"ZH-HANT"})
    );

    let server = Mock::answer(r#"{"Response":{"TargetText":"你好"}}"#);
    let (mut adapter, _) = backend(&settings(json!({
        "translate_engine_type":"TencentMechineTranslation",
        "tencentcloud_secret_id":"sample-id","tencentcloud_secret_key":"sample-key"
    })));
    server.redirect(&mut adapter);
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next();
    assert!(
        req.headers["authorization"]
            .to_str()
            .unwrap()
            .starts_with("TC3-HMAC-SHA256 Credential=sample-id/")
    );
    assert_eq!(req.headers["x-tc-region"], "ap-beijing");
    assert_eq!(req.headers["x-tc-action"], "TextTranslate");
    assert_eq!(
        req.json(),
        json!({"SourceText":"Hello","Source":"en","Target":"zh","ProjectId":0})
    );
}

#[test]
fn dify_and_anythingllm_keep_distinct_workflow_formats() {
    let server = Mock::answer(r#"{"data":{"outputs":{"text":"你好"}}}"#);
    let (adapter, _) = backend(&settings(
        json!({"translate_engine_type":"Dify","dify_url":format!("{}/v1/workflows/run",server.base),"dify_apikey":"d-key"}),
    ));
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next();
    assert_eq!(req.headers["authorization"], "Bearer d-key");
    assert_eq!(req.uri.path(), "/v1/workflows/run");
    assert_eq!(
        req.json()["inputs"],
        json!({"lang_in":"en","lang_out":"zh-CN","text":"Hello"})
    );

    let server = Mock::answer(r#"{"textResponse":"你好"}"#);
    let (adapter, _) = backend(&settings(
        json!({"translate_engine_type":"AnythingLLM","anythingllm_url":format!("{}/api/v1/workspace/math/chat",server.base),"anythingllm_apikey":"a-key"}),
    ));
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    let req = server.next();
    assert_eq!(req.headers["authorization"], "Bearer a-key");
    assert_eq!(req.uri.path(), "/api/v1/workspace/math/chat");
    assert_eq!(req.json()["sessionId"], "translation_expert");
    assert!(
        req.json()["message"][0]["content"]
            .as_str()
            .unwrap()
            .ends_with("\n\nHello")
    );
}

#[test]
fn dify_workflows_on_the_same_endpoint_keep_distinct_private_cache_keys() {
    let server = Mock::new(|_, request| {
        let translated = match request.headers["authorization"].to_str().unwrap() {
            "Bearer test-workflow-a" => "工作流甲",
            "Bearer test-workflow-b" => "工作流乙",
            _ => return response(401, "unexpected workflow"),
        };
        response(
            200,
            json!({"data":{"outputs":{"text":translated}}}).to_string(),
        )
    });
    let home = TempDir::new().unwrap();
    for (key, expected, cached) in [
        ("test-workflow-a", "工作流甲", false),
        ("test-workflow-b", "工作流乙", false),
        ("test-workflow-a", "工作流甲", true),
        ("test-workflow-b", "工作流乙", true),
    ] {
        let mut config = settings(json!({
            "translate_engine_type":"Dify",
            "dify_url":format!("{}/v1/workflows/run",server.base),
            "dify_apikey":key,
        }));
        config["translation"]["ignore_cache"] = json!(false);
        let (adapter, events) = backend_at(&config, &Value::Null, home.path());
        let (reply, hit, merged) =
            cache::with_hit_status(None, || adapter.translate("Hello", false));
        assert_eq!(reply.unwrap(), expected);
        assert_eq!((hit, merged), (cached, false));
        let events: Vec<_> = events.try_iter().collect();
        assert_eq!(events.len(), usize::from(!cached));
        assert!(!events.iter().any(|e| e.to_string().contains(key)));
    }
    assert_eq!(server.seen.try_iter().count(), 2);
    for file in std::fs::read_dir(home.path().join(".cache/pdf2zh")).unwrap() {
        let data = std::fs::read(file.unwrap().path()).unwrap();
        let raw = String::from_utf8_lossy(&data);
        assert!(!raw.contains("test-workflow-"));
        assert!(!raw.contains(&server.base));
    }
}

#[test]
fn google_and_bing_decode_html_and_keep_all_unicode_text_and_markers() {
    let server = Mock::answer("<div class=\"result-container\"> A &amp; B&#x200B; </div>");
    let (mut adapter, _) = backend(&settings(json!({"translate_engine_type":"Google"})));
    server.redirect(&mut adapter);
    let long = format!(
        "{} tail {{v3}} <s42>Hello</s42>, {{{{1}}}}",
        "字".repeat(5000)
    );
    let result = adapter.translate(&long, false).unwrap();
    assert_eq!(result, "A & B A & B {v3} <s42>A & B</s42>, {{1}}");
    let requests: Vec<_> = server.seen.try_iter().collect();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[0]
            .uri
            .query()
            .unwrap()
            .starts_with("tl=zh-CN&sl=en&q=")
    );
    assert!(requests[1].uri.query().unwrap().ends_with("q=tail"));
    assert!(requests[2].uri.query().unwrap().ends_with("q=Hello"));

    let server = Mock::new(|_, req| match req.uri.path() {
        "/translator" => response(
            200,
            r#"{"ig":"abcd"} data-iid="first" data-iid="last" params_AbusePreventionHelper = [1234,"token",456];"#,
        ),
        "/ttranslatev3" => response(200, r#"[{"translations":[{"text":"你好"}]}]"#),
        _ => response(404, "unexpected"),
    });
    let (mut adapter, _) = backend(&settings(json!({"translate_engine_type":"Bing"})));
    server.redirect(&mut adapter);
    assert_eq!(adapter.translate("Hello", false).unwrap(), "你好");
    assert_eq!(server.next().uri.path(), "/translator");
    let post = server.next();
    assert_eq!(post.uri.to_string(), "/ttranslatev3?IG=abcd&IID=last");
    assert_eq!(
        post.data,
        "fromLang=en&to=zh-Hans&text=Hello&token=token&key=1234"
    );
}

#[test]
fn client_cache_scopes_partition_hits_without_modifying_requests() {
    let server = Mock::answer(&completion("你好"));
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    let (adapter, _events) = backend_at(&config, &Value::Null, home.path());
    for (scope, expected) in [
        (None, false),
        (Some("a"), false),
        (Some("a"), true),
        (Some("b"), false),
        (None, true),
        (Some("a"), true),
    ] {
        let (result, hit, merged) = cache::with_hit_status(scope.map(|id| id.repeat(64)), || {
            adapter.translate("the same phrase", false)
        });
        assert_eq!(result.unwrap(), "你好");
        assert_eq!(hit, expected);
        assert!(!merged);
    }
    let sent: Vec<_> = server.seen.try_iter().map(|req| req.data).collect();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|body| body == &sent[0]));
    assert!(!sent[0].contains(&"a".repeat(64)));
}

#[test]
fn cache_coalesces_parallel_misses_and_persists_only_hashed_keys() {
    let server = Mock::answer(&completion("你好"));
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["custom_system_prompt"] = json!("private prompt");
    let source = "private paragraph";
    {
        let (adapter, events) = backend_at(&config, &Value::Null, home.path());
        let barrier = std::sync::Barrier::new(8);
        let reused = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    let (result, hit, merged) =
                        cache::with_hit_status(None, || adapter.translate(source, false));
                    assert_eq!(result.unwrap(), "你好");
                    assert!(!(hit && merged));
                    reused.fetch_add(usize::from(hit || merged), Ordering::Relaxed);
                });
            }
        });
        assert_eq!(reused.load(Ordering::Relaxed), 7);
        let (result, hit, merged) =
            cache::with_hit_status(None, || adapter.translate(source, false));
        assert_eq!(result.unwrap(), "你好");
        assert!(hit && !merged);
        assert_eq!(server.seen.try_iter().count(), 1);
        assert_eq!(events.try_iter().count(), 1);
        assert_eq!(adapter.token_usage().total, 10);
        adapter.translate(source, true).unwrap();
        adapter.translate(source, true).unwrap();
        assert_eq!(server.seen.try_iter().count(), 2);
    }
    let path = home.path().join(".cache/pdf2zh/translations.v1.db");
    let data = std::fs::read(&path).unwrap();
    let raw = String::from_utf8_lossy(&data);
    for secret in ["secret-test-key", "private prompt", source, &server.base] {
        assert!(!raw.contains(secret));
    }
    let run = |config: &Value| {
        let (adapter, _) = backend_at(config, &Value::Null, home.path());
        assert_eq!(adapter.translate(source, false).unwrap(), "你好");
        server.seen.try_iter().count()
    };
    assert_eq!(run(&config), 0);
    config["translate_engine_settings"]["openai_api_key"] = json!("rotated-key");
    assert_eq!(run(&config), 0);
    config["translation"]["custom_system_prompt"] = json!("different");
    assert_eq!(run(&config), 1);
    config["translate_engine_settings"]["openai_model"] = json!("other");
    assert_eq!(run(&config), 1);
    config["translate_engine_settings"]["openai_base_url"] = json!(format!("{}/api", server.base));
    assert_eq!(run(&config), 1);
    config["translation"]["lang_in"] = json!("fr");
    assert_eq!(run(&config), 1);
    let glossary = home.path().join("glossary.csv");
    config["translation"]["glossaries"] = json!(glossary);
    std::fs::write(&glossary, "source,target\na,b\n").unwrap();
    assert_eq!(run(&config), 1);
    assert_eq!(run(&config), 0);
    std::fs::write(&glossary, "source,target\na,c\n").unwrap();
    assert_eq!(run(&config), 1);
}

#[test]
fn restoring_auto_terms_keeps_batch_hits_but_active_csv_terms_and_models_stay_distinct() {
    use brayer::engine::{glossary::GlossaryEntry, own_engine::translate_batch};

    let server = Mock::new(|_, request| {
        let payload = request.json();
        let user = payload["messages"][1]["content"].as_str().unwrap();
        let answer = if user.contains("| velocity | 速率 |") {
            "速率很大。"
        } else {
            "速度很大。"
        };
        let row = json!([{"id":0, "output":answer}]);
        response(200, completion(&row.to_string()))
    });
    let home = TempDir::new().unwrap();
    let path = home.path().join("auto_extracted_glossary.csv");
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    let run = |cfg: &Value, glossary: &Glossary, expected: &str, cached| {
        let (adapter, _) = backend_at(cfg, &Value::Null, home.path());
        let (result, hit, merged) = cache::with_hit_status(None, || {
            translate_batch(
                &adapter,
                &["The velocity is high.".to_owned()],
                "",
                std::slice::from_ref(glossary),
                "",
                false,
                "",
                &[false],
                &[None],
            )
        });
        assert_eq!(result, [Some(expected.to_owned())]);
        assert_eq!((hit, merged), (cached, false));
    };

    let auto = Glossary::new("auto", [GlossaryEntry::new("velocity", "速度", None)]);
    run(&config, &auto, "速度很大。", false);

    // The task controller replays the stored CSV as a user glossary and
    // disables extraction. Use its validator and the actual CSV parser.
    let csv = auto.to_csv();
    let record = json!({"key":"test", "sha256":crate::files::digest(csv.as_bytes()), "csv":csv});
    let restored =
        pdfmath_core::jobs::restore(record.to_string().as_bytes(), "test", "zh-CN").unwrap();
    std::fs::write(&path, restored).unwrap();
    config["translation"]["no_auto_extract_glossary"] = json!(true);
    config["translation"]["glossaries"] = json!(path);
    let read = || Glossary::from_csv(&path, "zh-CN").unwrap();
    run(&config, &read(), "速度很大。", true);
    std::fs::write(&path, "source,target\nvelocity,速度\nmass,质量\n").unwrap();
    run(&config, &read(), "速度很大。", true);
    std::fs::write(&path, "source,target\nvelocity,速率\nmass,质量\n").unwrap();
    run(&config, &read(), "速率很大。", false);
    config["translate_engine_settings"]["openai_model"] = json!("changed-model");
    run(&config, &read(), "速率很大。", false);
    assert_eq!(server.seen.try_iter().count(), 3);
}

#[test]
fn plain_machine_segments_reuse_only_matching_models_and_options() {
    let server = Mock::answer(&completion("速度"));
    let home = TempDir::new().unwrap();
    let mut config = settings(json!({
        "translate_engine_type":"QwenMt",
        "qwenmt_model":"qwen-mt-plus",
        "qwenmt_base_url":server.base,
        "qwenmt_api_key":"test-only",
        "ali_domains":"physics"
    }));
    config["translation"]["ignore_cache"] = json!(false);
    let run = |cfg: &Value, text: &str, expected: &str, cached| {
        let (adapter, _) = backend_at(cfg, &Value::Null, home.path());
        assert!(!adapter.supports_prompt());
        let (result, hit, merged) = cache::with_hit_status(None, || adapter.translate(text, false));
        assert_eq!(result.unwrap(), expected);
        assert_eq!((hit, merged), (cached, false));
    };
    run(&config, "Velocity {v0} 42", "速度 {v0} 42", false);
    run(&config, "Velocity {v7} 10", "速度 {v7} 10", true);
    config["translate_engine_settings"]["qwenmt_model"] = json!("qwen-mt-turbo");
    run(&config, "Velocity {v7} 10", "速度 {v7} 10", false);
    config["translate_engine_settings"]["ali_domains"] = json!("economics");
    run(&config, "Velocity {v7} 10", "速度 {v7} 10", false);
    let messages: Vec<_> = server.seen.try_iter().map(|req| req.json()).collect();
    assert_eq!(messages.len(), 3);
    assert!(
        messages
            .iter()
            .all(|p| p["messages"][0]["content"] == "Velocity")
    );
    assert_eq!(messages[2]["translation_options"]["domains"], "economics");
}

#[test]
fn ollama_sdk_bare_hosts_are_validated_before_cache_and_dispatch() {
    let detail = |host: &str| {
        settings(json!({
            "translate_engine_type":"Ollama", "ollama_host":host, "ollama_model":"local"
        }))
    };
    for (raw, expected) in [
        ("localhost", "http://localhost:11434"),
        (
            "model.internal/gateway/",
            "http://model.internal:11434/gateway",
        ),
        ("127.0.0.1:80", "http://127.0.0.1"),
        (":5111", "http://127.0.0.1:5111"),
        ("[::1]", "http://[::1]:11434"),
        ("[::1]:5111/proxy", "http://[::1]:5111/proxy"),
        ("https://model.invalid", "https://model.invalid"),
    ] {
        let mut config = detail(raw);
        crate::settings::validate_model(&mut config).unwrap();
        assert_eq!(config["translate_engine_settings"]["ollama_host"], expected);
    }
    for raw in [
        "/missing-host",
        "//other.invalid",
        "key@host",
        "host:1?key=test",
        "host#fragment",
        "host:0",
        "host:",
        "host:65536",
        "file:///tmp",
        "bad host",
        "http:/host",
    ] {
        assert!(
            crate::settings::validate_model(&mut detail(raw)).is_err(),
            "{raw}"
        );
    }
    let mut other = settings(json!({
        "translate_engine_type":"OpenAI","openai_api_key":"test","openai_base_url":"host:11434"
    }));
    assert!(crate::settings::validate_model(&mut other).is_err());
    let first = Mock::answer(r#"{"message":{"content":"第一台"},"done":true}"#);
    let second = Mock::answer(r#"{"message":{"content":"第二台"},"done":true}"#);
    let home = TempDir::new().unwrap();
    for (host, expected) in [
        (first.base.trim_start_matches("http://"), "第一台"),
        (first.base.as_str(), "第一台"),
        (second.base.trim_start_matches("http://"), "第二台"),
    ] {
        let mut config = detail(host);
        config["translation"]["ignore_cache"] = json!(false);
        crate::settings::validate_model(&mut config).unwrap();
        let (adapter, _) = backend_at(&config, &Value::Null, home.path());
        assert_eq!(adapter.translate("example", false).unwrap(), expected);
    }
    assert_eq!(first.next().uri.path(), "/api/chat");
    assert_eq!(second.next().uri.path(), "/api/chat");
    assert_eq!(first.seen.try_iter().count(), 0);
}

#[test]
fn ollama_cache_distinguishes_different_effective_completion_limits() {
    let server = Mock::answer(r#"{"message":{"content":"译文"},"done":true}"#);
    let home = TempDir::new().unwrap();
    let mut config = settings(json!({
        "translate_engine_type":"Ollama", "ollama_host":server.base,
        "ollama_model":"gemma2", "num_predict":-1,
    }));
    config["translation"]["ignore_cache"] = json!(false);
    let (adapter, _) = backend_at(&config, &Value::Null, home.path());
    let prompt = format_plain_prompt("zh-CN", "velocity");
    for _ in 0..2 {
        adapter.translate("velocity", false).unwrap();
        adapter.llm_translate(&prompt, false, false).unwrap();
    }
    let text = server.next().json();
    let raw = server.next().json();
    assert_eq!(text["messages"], raw["messages"]);
    assert_eq!(text["options"]["num_predict"], 40);
    assert_eq!(raw["options"]["num_predict"], prompt.chars().count() * 5);
    assert_eq!(server.seen.try_iter().count(), 0);
}

#[test]
fn compatible_gateways_with_empty_refusal_preserve_valid_text_and_term_receipts() {
    let server = Mock::new(|i, _| {
        let mut reply: Value =
            serde_json::from_str(&completion(if i == 6 { "[]" } else { "译文" })).unwrap();
        let choice = &mut reply["choices"][0];
        choice["finish_reason"] = json!(if i == 2 { "content_filter" } else { "stop" });
        choice["message"]["refusal"] = match i {
            0 => json!(true),
            1 => json!({"code":"blocked"}),
            2 | 3 => json!(""),
            4 => json!(false),
            5 => Value::Null,
            _ => json!(" \t"),
        };
        response(200, reply.to_string())
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    let (adapter, events) = backend_at(&config, &Value::Null, home.path());
    for _ in 0..3 {
        assert!(adapter.translate("same source", false).is_err());
    }
    for _ in 0..2 {
        assert_eq!(adapter.translate("same source", false).unwrap(), "译文");
    }
    assert_eq!(adapter.translate("other input", false).unwrap(), "译文");
    assert_eq!(adapter.translate("third input", false).unwrap(), "译文");
    for _ in 0..2 {
        assert_eq!(adapter.llm_translate_terms("extract", false).unwrap(), "[]");
    }
    let calls: Vec<_> = events.try_iter().collect();
    assert_eq!(calls.len(), 7);
    assert!(calls[..3].iter().all(|e| e["status"] == "error"));
    assert!(calls[3..].iter().all(|e| e["status"] == "ok"));
    assert_eq!(calls[6]["kind"], "terminology");
    assert_eq!(adapter.token_usage().total, 70);
    assert_eq!(server.seen.try_iter().count(), 7);
}

#[test]
fn truncated_or_refused_completions_report_usage_without_caching_text() {
    let server = Mock::new(|i, _| {
        let mut value: Value = serde_json::from_str(&completion("ok")).unwrap();
        let choice = &mut value["choices"][0];
        match i {
            0 => choice["finish_reason"] = json!("length"),
            1 => choice["message"]["refusal"] = json!("refused"),
            2 => choice["message"]["content"] = Value::Null,
            3 => choice["message"]["content"] = json!("<think>unfinished"),
            _ => {}
        }
        response(200, value.to_string())
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    let (adapter, events) = backend_at(&config, &Value::Null, home.path());
    for i in 1..=4 {
        assert!(adapter.translate("same source", false).is_err());
        let event = events.try_recv().unwrap();
        assert_eq!(event["status"], "error");
        assert_eq!(event["code"], "invalid_response");
        assert_eq!(event["input_tokens"], 7);
        assert_eq!(event["output_tokens"], 3);
        assert_eq!(adapter.token_usage().total, i * 10);
    }
    for _ in 0..2 {
        assert_eq!(adapter.translate("same source", false).unwrap(), "ok");
    }
    assert_eq!(server.seen.try_iter().count(), 5);
    let usage = adapter.token_usage();
    assert_eq!(
        (usage.prompt, usage.completion, usage.total, usage.cached),
        (35, 15, 50, 10)
    );

    let terms = Mock::answer(
        r#"{"message":{"content":"[]"},"done_reason":"length","prompt_eval_count":8,"eval_count":1}"#,
    );
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    config["term_extraction_engine_settings"] = json!({"translate_engine_type":"Ollama","ollama_host":terms.base,"ollama_model":"term-model"});
    let (adapter, events) = backend_at(&config, &Value::Null, home.path());
    assert!(adapter.llm_translate_terms("extract", false).is_err());
    let event = events.try_recv().unwrap();
    assert_eq!(event["kind"], "terminology");
    assert_eq!(event["status"], "error");
    assert_eq!(event["input_tokens"], 8);
    assert_eq!(event["output_tokens"], 1);
    assert_eq!(adapter.token_usage().total, 9);
}

#[test]
fn errors_never_leak_secrets_or_poison_cache_and_redirects_are_not_followed() {
    let redirected = Mock::answer(&completion("must never run"));
    let location = redirected.base.clone();
    let server = Mock::new(move |i, _| match i {
        0 => response(400, "secret-test-key"),
        1 => Response::builder()
            .status(307)
            .header("location", &location)
            .body(Body::empty())
            .unwrap(),
        2 => response(200, completion("secret-test-key")),
        3 => response(
            200,
            r#"{"choices":[{"finish_reason":"length","message":{"content":"truncated"}}]}"#,
        ),
        4 => response(200, r#"{"choices":[{"message":{"content":" "}}]}"#),
        5 => response(200, completion("<think>unfinished")),
        6 => response(200, "invalid json"),
        7 => response(200, completion(&"a".repeat(MAX_REPLY_BYTES))),
        _ => response(200, completion("done")),
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    let (adapter, events) = backend_at(&config, &Value::Null, home.path());
    for i in 0..8 {
        let failure = adapter.translate("hello", false).unwrap_err();
        let event = events.try_recv().unwrap();
        assert_eq!(event["status"], "error");
        assert_eq!(
            event["code"],
            match i {
                0 => "http_400",
                1 => "http_307",
                _ => "invalid_response",
            }
        );
        for secret in ["secret-test-key", &server.base, "hello"] {
            assert!(!failure.to_string().contains(secret));
            assert!(!event.to_string().contains(secret));
        }
    }
    assert_eq!(adapter.translate("hello", false).unwrap(), "done");
    assert_eq!(adapter.translate("hello", false).unwrap(), "done");
    assert_eq!(server.seen.try_iter().count(), 9);
    assert!(redirected.seen.try_recv().is_err());
}

#[test]
fn throttled_retry_claims_new_budget_and_reports_each_attempt() {
    let server = Mock::new(|i, _| {
        if i == 0 {
            Response::builder()
                .status(429)
                .header("retry-after-ms", "80")
                .body(Body::empty())
                .unwrap()
        } else {
            response(200, completion("ok"))
        }
    });
    let (adapter, events) = backend(&server.openai());
    let (send, hook) = mpsc::channel();
    adapter.set_response_hook(Arc::new(move |code, after| {
        send.send((code, after)).unwrap()
    }));
    assert_eq!(adapter.translate("A", false).unwrap(), "ok");
    let first = server.next();
    let second = server.next();
    assert!(second.at.duration_since(first.at) >= Duration::from_millis(70));
    assert_eq!(hook.try_recv().unwrap(), (429, Some(0.08)));
    assert_eq!(hook.try_recv().unwrap(), (200, None));
    assert_eq!(events.try_recv().unwrap()["code"], "http_429");
    assert_eq!(events.try_recv().unwrap()["status"], "ok");
}

fn stalled() -> Response<Body> {
    let stream = futures_util::stream::pending::<Result<Vec<u8>, std::io::Error>>();
    response(200, Body::from_stream(stream))
}

#[test]
fn cancellation_interrupts_active_io_and_a_queued_term_request() {
    let server = Mock::new(|_, _| stalled());
    let mut config = server.openai();
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    let (adapter, events) = backend_at(&config, &json!({"api_inflight_limit":1}), Path::new("/"));
    let local = Arc::new(AtomicBool::new(false));
    adapter.set_cancel(local.clone());
    thread::scope(|scope| {
        let body = scope.spawn(|| adapter.translate("A", false));
        server.next();
        let term = scope.spawn(|| adapter.llm_translate_terms("B", false));
        assert!(
            server
                .seen
                .recv_timeout(Duration::from_millis(100))
                .is_err()
        );
        let start = Instant::now();
        local.store(true, Ordering::Relaxed);
        assert_eq!(body.join().unwrap().unwrap_err().error_type, "Cancelled");
        assert_eq!(term.join().unwrap().unwrap_err().error_type, "Cancelled");
        assert!(start.elapsed() < Duration::from_secs(2));
    });
    assert_eq!(events.try_recv().unwrap()["status"], "cancelled");
    assert!(events.try_recv().is_err());
    adapter.set_cancel(Arc::new(AtomicBool::new(false)));
    adapter.root.store(true, Ordering::Relaxed);
    assert_eq!(
        adapter.translate("C", false).unwrap_err().error_type,
        "Cancelled"
    );
    assert!(server.seen.try_recv().is_err());
}

#[test]
fn cancellation_wakes_retry_after_and_timeout_is_not_replayed() {
    let server = Mock::new(|_, _| {
        Response::builder()
            .status(429)
            .header("retry-after", "60")
            .body(Body::empty())
            .unwrap()
    });
    let (adapter, events) = backend(&server.openai());
    thread::scope(|scope| {
        let call = scope.spawn(|| adapter.translate("A", false));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap()["code"],
            "http_429"
        );
        adapter.root.store(true, Ordering::Relaxed);
        assert_eq!(call.join().unwrap().unwrap_err().error_type, "Cancelled");
    });
    assert_eq!(server.seen.try_iter().count(), 1);
    let server = Mock::new(|_, _| stalled());
    let mut config = server.openai();
    config["translate_engine_settings"]["openai_timeout"] = json!("0.3");
    let (adapter, events) = backend(&config);
    assert_eq!(
        adapter.translate("A", false).unwrap_err().error_type,
        "APITimeoutError"
    );
    assert_eq!(events.try_recv().unwrap()["code"], "timeout");
    assert_eq!(server.seen.try_iter().count(), 1);
}

#[test]
fn separate_term_pool_and_shared_policy_limit_requests() {
    let tr = json!({"qps":1000,"pool_max_workers":3,"term_qps":1000,"term_pool_max_workers":1});
    let budget = Budget::new(&tr, &json!({"api_qps_cap":20,"api_inflight_limit":2}));
    let cancel = Cancel {
        root: Arc::new(AtomicBool::new(false)),
        session: Arc::new(AtomicBool::new(false)),
    };
    let started = Instant::now();
    let stopped = OnceLock::new();
    let term = budget.acquire(Kind::Terms, &cancel, &stopped).unwrap();
    let body = budget.acquire(Kind::Body, &cancel, &stopped).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(35));
    let (done, ready) = mpsc::channel();
    thread::scope(|scope| {
        let caller = scope.spawn(|| {
            let _slot = budget.acquire(Kind::Terms, &cancel, &stopped).unwrap();
            done.send(()).unwrap();
        });
        drop(body);
        assert!(ready.recv_timeout(Duration::from_millis(120)).is_err());
        drop(term);
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        caller.join().unwrap();
    });
}

#[cfg(unix)]
#[test]
fn local_cli_uses_stdin_and_postprocess_without_shell_interpolation() {
    let config = settings(json!({"translate_engine_type":"CLITranslator",
        "clitranslator_command":"/bin/cat","clitranslator_postprocess_command":"tr 'a-z' 'A-Z'"}));
    let (adapter, events) = backend(&config);
    assert_eq!(
        adapter.translate("hi $(echo no) {v2}", false).unwrap(),
        "HI $(ECHO NO) {v2}"
    );
    assert_eq!(events.try_recv().unwrap()["status"], "ok");
    let bad = settings(
        json!({"translate_engine_type":"CLITranslator","clitranslator_command":"/bin/false"}),
    );
    let (adapter, _) = backend(&bad);
    assert_eq!(
        adapter.translate("hello", false).unwrap_err().error_type,
        "ProcessError"
    );
}

#[cfg(unix)]
#[test]
fn claude_stream_integration_uses_only_text_blocks() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempDir::new().unwrap();
    let script = home.path().join("mock claude");
    std::fs::write(&script,r#"#!/bin/sh
test -z "$ANTHROPIC_API_KEY" || exit 1
grep -q 'hello' || exit 1
echo '{"type":"assistant","message":{"content":[{"type":"thinking","text":"hidden"},{"type":"text","text":"翻"}]}}'
echo '{"type":"text","text":"译"}'
echo '{"type":"result","result":"翻译","usage":{"input_tokens":3,"output_tokens":2}}'
"#).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (adapter, _) = backend(&settings(
        json!({"translate_engine_type":"ClaudeCode","claude_code_path":script}),
    ));
    assert_eq!(adapter.translate("hello", false).unwrap(), "翻译");
    assert_eq!(adapter.token_usage().total, 5);
}

#[test]
fn invalid_credentials_do_not_trigger_batch_fallback_or_queued_calls() {
    for code in [401, 402, 403, 404] {
        let server = Mock::new(move |_, _| response(code, "secret-test-key"));
        let mut config = server.openai();
        config["translation"]["no_auto_extract_glossary"] = json!(false);
        let (adapter, events) =
            backend_at(&config, &json!({"api_inflight_limit":1}), Path::new("/"));
        thread::scope(|scope| {
            for _ in 0..5 {
                scope.spawn(|| {
                    assert!(
                        adapter
                            .llm_translate_messages(Some("system"), "batch", true, true)
                            .is_err()
                    );
                    assert!(adapter.translate("paragraph", true).is_err());
                    assert!(adapter.llm_translate_terms("terms", true).is_err());
                });
            }
        });
        assert_eq!(server.seen.try_iter().count(), 1);
        let event = events.try_recv().unwrap();
        assert_eq!(event["code"], format!("http_{code}"));
        assert!(!event.to_string().contains("secret-test-key"));
        assert!(events.try_recv().is_err());
    }
}

#[test]
fn distinct_term_auth_failure_does_not_disable_main_channel() {
    let body = Mock::answer(&completion("ok"));
    let term = Mock::new(|_, _| response(401, "invalid"));
    let mut config = body.openai();
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    config["term_extraction_engine_settings"] = term.openai()["translate_engine_settings"].clone();
    let (adapter, _) = backend(&config);
    for _ in 0..2 {
        assert!(adapter.llm_translate_terms("extract", true).is_err());
    }
    assert_eq!(term.seen.try_iter().count(), 1);
    assert_eq!(adapter.translate("hello", false).unwrap(), "ok");
    assert_eq!(body.seen.try_iter().count(), 1);
}

#[test]
fn brayer_batch_preserves_custom_prompt_context_glossary_and_placeholders() {
    use brayer::engine::{
        glossary::{Glossary, GlossaryEntry},
        own_engine::translate_batch,
    };

    let server = Mock::new(|index, _| {
        let answer = if index == 0 {
            "malformed"
        } else {
            r#"{"translations":[{"id":0,"output":"标量 {v1} 很大。"},{"id":1,"output":"第二句话。"}]}"#
        };
        response(200, completion(answer))
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["custom_system_prompt"] = json!("/no_think");
    let (adapter, _) = backend_at(&config, &Value::Null, home.path());
    let texts = [
        "The scalar {v1} is large.".to_owned(),
        "A second sentence.".to_owned(),
    ];
    let glossary = [Glossary::new(
        "rules",
        [GlossaryEntry::new("scalar", "标量", None)],
    )];
    let translate = |context: &str| {
        translate_batch(
            &adapter,
            &texts,
            context,
            &glossary,
            "paper overview",
            false,
            "author note",
            &[false, false],
            &[None, None],
        )
    };
    assert_eq!(translate("prior sentence"), vec![None, None]);
    let expected = vec![
        Some("标量 {v1} 很大。".to_owned()),
        Some("第二句话。".to_owned()),
    ];
    assert_eq!(translate("prior sentence"), expected);
    assert_eq!(translate("prior sentence"), expected);
    assert_eq!(translate("other context"), expected);
    let first = server.next().json();
    let system = first["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("/no_think\n\n"));
    assert!(system.contains("paper overview"));
    assert!(!system.contains("You are a professional"));
    assert_eq!(system.matches("Follow all rules strictly.").count(), 1);
    let user = first["messages"][1]["content"].as_str().unwrap();
    for expected in [
        "prior sentence",
        "author note",
        "| scalar | 标量 |",
        "The scalar {v1} is large.",
        "A second sentence.",
    ] {
        assert!(user.contains(expected));
    }
    assert_eq!(server.seen.try_iter().count(), 2);
}

#[cfg(target_os = "linux")]
#[test]
fn cancellation_and_timeout_reap_external_processes() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempDir::new().unwrap();
    let script = home.path().join("child");
    let pidfile = home.path().join("pid");
    std::fs::write(&script, "#!/bin/sh\necho $$ > \"$1\"\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let command = format!("'{}' '{}'", script.display(), pidfile.display());
    let wait = |action: &dyn Fn() -> bool| {
        let until = Instant::now() + Duration::from_secs(4);
        while !action() {
            assert!(
                Instant::now() < until,
                "child process did not start or stop"
            );
            thread::sleep(Duration::from_millis(10));
        }
    };
    for cancel in [false, true] {
        let config = settings(
            json!({"translate_engine_type":"CLITranslator","clitranslator_command":command,
            "clitranslator_timeout":if cancel {30} else {1}}),
        );
        let (adapter, events) = backend(&config);
        thread::scope(|scope| {
            let worker = scope.spawn(|| adapter.translate("input", true));
            wait(&|| std::fs::read_to_string(&pidfile).is_ok_and(|s| !s.trim().is_empty()));
            let pid = std::fs::read_to_string(&pidfile)
                .unwrap()
                .trim()
                .parse::<u32>()
                .unwrap();
            let process = PathBuf::from(format!("/proc/{pid}"));
            if cancel {
                adapter.root.store(true, Ordering::Relaxed);
            }
            assert!(worker.join().unwrap().is_err());
            let expected = if cancel { "cancelled" } else { "timeout" };
            assert_eq!(events.try_recv().unwrap()["code"], expected);
            wait(&|| !process.exists());
            std::fs::remove_file(&pidfile).unwrap();
        });
    }
}

#[test]
fn direct_translation_reads_only_matching_user_terms_and_keeps_the_custom_role() {
    let server = Mock::answer(&completion("语言模型"));
    let home = TempDir::new().unwrap();
    let first = home.path().join("first.csv");
    let second = home.path().join("second.csv");
    std::fs::write(
        &first,
        "source,target\nLanguage model,语言模型\nabsent,无关\n",
    )
    .unwrap();
    std::fs::write(&second, "source,target\nlanguage MODEL,重复条目\n").unwrap();
    let mut config = server.openai();
    config["translation"]["custom_system_prompt"] = json!("Use formal language");
    config["translation"]["glossaries"] =
        json!(format!("{};{}", first.display(), second.display()));
    let (adapter, _) = backend_at(&config, &Value::Null, home.path());
    assert_eq!(
        adapter.translate("Language model", true).unwrap(),
        "语言模型"
    );
    let request = server.next().json();
    assert_eq!(request["messages"][0]["content"], "Use formal language");
    let user = request["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("| Language model | 语言模型 |"));
    assert!(!user.contains("重复条目"));
    assert!(!user.contains("无关"));
    assert!(user.ends_with("Language model"));
}

#[test]
fn glossary_language_precedence_changes_the_final_prompt_and_cache_key() {
    let server = Mock::new(|_, request| {
        let data = request.json();
        let prompt = data["messages"][0]["content"].as_str().unwrap();
        let target = if prompt.contains("| salt | 食盐 |") {
            "食盐"
        } else {
            "盐"
        };
        response(200, completion(target))
    });
    let home = TempDir::new().unwrap();
    let first = home.path().join("first.csv");
    let second = home.path().join("second.csv");
    let initial = "source,target,tgt_lng\nsalt,盐,zh\n";
    std::fs::write(&first, initial).unwrap();
    std::fs::write(&second, "source,target,tgt_lng\nsalt,后续词表,zh-CN\n").unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["glossaries"] =
        json!(format!("{};{}", first.display(), second.display()));
    let translated = || {
        let (adapter, _) = backend_at(&config, &Value::Null, home.path());
        adapter.translate("salt", false).unwrap()
    };
    assert_eq!(translated(), "盐");
    assert_eq!(translated(), "盐");
    // Simulate a new document task after editing the first file in place.
    std::fs::write(&first, format!("{initial}salt,食盐,ZH_cn\n")).unwrap();
    assert_eq!(translated(), "食盐");
    assert_eq!(translated(), "食盐");
    let requests: Vec<_> = server.seen.try_iter().collect();
    assert_eq!(requests.len(), 2);
    for (request, expected) in requests.iter().zip(["盐", "食盐"]) {
        let data = request.json();
        let prompt = data["messages"][0]["content"].as_str().unwrap();
        assert!(prompt.contains(&format!("| salt | {expected} |")));
        assert!(!prompt.contains("后续词表"));
    }
}

#[test]
fn valid_json_with_invalid_fields_never_poisons_body_or_term_caches() {
    let server = Mock::new(|index, _| {
        response(
            200,
            completion(match index {
                0 => r#"[{"id":0,"output":"丢了公式"}]"#,
                1 => r#"[{"id":0,"output":"得到公式 {v0}"}]"#,
                2 => r#"{"error":"service unavailable"}"#,
                3 => r#"[{"src":"null","tgt":"坏\u0000词条"}]"#,
                _ => r#"[{"src":"Scalar","tgt":"标量"}]"#,
            }),
        )
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    let (adapter, _) = backend_at(&config, &Value::Null, home.path());
    let body = || {
        adapter
            .llm_translate(
                "## Here is the input:\n\n[{\"id\":0,\"input\":\"Formula {v0}\"}]",
                false,
                true,
            )
            .unwrap()
    };
    assert!(body().contains("丢了公式"));
    assert!(body().contains("得到公式"));
    assert!(body().contains("得到公式"));
    let terms = || adapter.llm_translate_terms("extract", false).unwrap();
    assert!(terms().contains("error"));
    assert!(terms().contains(r"\u0000"));
    assert!(terms().contains("标量"));
    assert!(terms().contains("标量"));
    assert_eq!(server.seen.try_iter().count(), 5);
}

#[test]
fn prose_cache_checks_cover_batch_plain_and_raw_machine_input() {
    const TEXT: &str = "Several independent experiments confirmed that adding a small amount of salt to the mixture changes the initial speed of the chemical reaction.";
    const FRENCH: &str = "Plusieurs expériences ont confirmé que le sel modifie la vitesse initiale de la réaction chimique.";
    let server = Mock::new(|index, _| {
        let reply = match index {
            0 => "Oui.".to_owned(),
            1 | 2 => FRENCH.to_owned(),
            3 => json!([{"id":0,"output":TEXT.replace('.', "!")}]).to_string(),
            4 => json!([{"id":0,"output":FRENCH}]).to_string(),
            _ => TEXT.to_owned(),
        };
        response(200, completion(&reply))
    });
    let home = TempDir::new().unwrap();
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["lang_in"] = json!("auto");
    config["translation"]["lang_out"] = json!("fr");
    let (adapter, _) = backend_at(&config, &Value::Null, home.path());
    // The direct API delivers the original response. The PDF dispatcher
    // owns any fallback, and the cache cannot poison later calls.
    assert_eq!(adapter.translate(TEXT, false).unwrap(), "Oui.");
    assert_eq!(adapter.translate(TEXT, false).unwrap(), FRENCH);
    assert_eq!(adapter.translate(TEXT, false).unwrap(), FRENCH);
    // Revalidate an existing SQLite entry written by an older version.
    let path = home.path().join(".cache/pdf2zh/translations.v1.db");
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.execute("UPDATE reply SET text='Oui.' WHERE text=?1", [FRENCH])
            .unwrap(),
        1
    );
    assert_eq!(adapter.translate(TEXT, false).unwrap(), FRENCH);
    assert_eq!(adapter.translate(TEXT, false).unwrap(), FRENCH);
    let prompt = format!(
        "## Here is the input:\n\n{}",
        json!([{"id":0,"input":TEXT}])
    );
    let batch = || adapter.llm_translate(&prompt, false, true).unwrap();
    assert!(batch().contains("reaction!"));
    assert!(batch().contains(FRENCH));
    assert!(batch().contains(FRENCH));

    config["translation"]["lang_out"] = json!("en-US");
    let (english, _) = backend_at(&config, &Value::Null, home.path());
    assert_eq!(english.translate(TEXT, false).unwrap(), TEXT);
    assert_eq!(english.translate(TEXT, false).unwrap(), TEXT);
    assert_eq!(server.seen.try_iter().count(), 6);

    let google = Mock::new(|index, _| {
        let value = if index == 0 { TEXT } else { FRENCH };
        response(
            200,
            format!("<div class=\"result-container\">{value}</div>"),
        )
    });
    config["translation"]["lang_out"] = json!("fr");
    config["translate_engine_settings"] = json!({"translate_engine_type":"Google"});
    let (mut machine, _) = backend_at(&config, &Value::Null, home.path());
    google.redirect(&mut machine);
    assert_eq!(machine.translate(TEXT, false).unwrap(), TEXT);
    assert_eq!(machine.translate(TEXT, false).unwrap(), FRENCH);
    assert_eq!(machine.translate(TEXT, false).unwrap(), FRENCH);
    assert_eq!(google.seen.try_iter().count(), 2);
}

#[test]
fn machine_markers_and_pure_numbers_never_leave_the_worker() {
    let server = Mock::answer("<div class=\"result-container\">科学</div>");
    let (mut adapter, _) = backend(&settings(json!({"translate_engine_type":"Google"})));
    server.redirect(&mut adapter);
    let markers =
        "5.20 ≤ 7 {v0} \u{e000}\u{e801}<s1>{{3}}</s1>\u{e800}<style id='2'>{ v 42 }</style>";
    assert_eq!(adapter.translate(markers, false).unwrap(), markers);
    assert!(server.seen.try_recv().is_err());
    let mixed = format!("{markers} science");
    assert_eq!(
        adapter.translate(&mixed, false).unwrap(),
        format!("{markers} 科学")
    );
    assert_eq!(
        server.next().uri.query().unwrap(),
        "tl=zh-CN&sl=en&q=science"
    );
}

fn pipe_output(bytes: &[u8]) -> Vec<Value> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect()
}

#[test]
fn pipe_shares_channels_cache_and_cumulative_usage_without_probing() {
    let home = TempDir::new().unwrap();
    let body = Mock::new(|_, req| {
        let data = req.json();
        let last = data["messages"].as_array().unwrap().last().unwrap();
        let prompt = last["content"].as_str().unwrap();
        response(
            200,
            completion(if prompt == "raw prompt" {
                "模型直接回答"
            } else {
                "译文"
            }),
        )
    });
    let term = Mock::new(|_, req| {
        let data = req.json();
        let prompt = &data["messages"][0]["content"];
        response(
            200,
            completion(if prompt == "extract" {
                "[]"
            } else if prompt == &format_plain_prompt("zh-CN", "What is a word?") {
                "术语引擎普通译文"
            } else {
                "unexpected prompt"
            }),
        )
    });
    let mut config = body.openai();
    config["translation"]["no_auto_extract_glossary"] = json!(false);
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["pool_max_workers"] = json!(3);
    config["term_extraction_engine_settings"] = term.openai()["translate_engine_settings"].clone();
    let frames = [
        json!({"settings":config}),
        json!({"id":12,"kind":"prompt","text":"raw prompt","ignore_cache":false}),
        json!({"id":2,"kind":"term","text":"extract","json_mode":true}),
        json!({"id":4,"kind":"term_text","text":"What is a word?"}),
        json!({"id":7,"kind":"text","text":"What is a word?"}),
        json!({"id":3,"kind":"prompt","text":"raw prompt"}),
        json!({"id":9,"kind":"unknown","text":"do not leak this"}),
        json!({"id":10,"kind":"text","text":"do not leak this","cache_scope":"private"}),
    ];
    let input = frames
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\r\n");
    let mut bytes = Vec::new();
    pipe::serve(input.as_bytes(), &mut bytes, Some(home.path())).unwrap();
    let replies = pipe_output(&bytes);
    assert_eq!(replies.len(), frames.len());
    assert_eq!(
        replies[0],
        json!({"type":"ready","supports_prompt":true,"term_supports_prompt":true,"supports_term_text":true,"supports_cache_scope":true})
    );
    let mut previous = [0; 2];
    for frame in &replies[1..] {
        match frame["id"].as_u64().unwrap() {
            12 | 3 => assert_eq!(frame["output"], "模型直接回答"),
            2 => assert_eq!(frame["output"], "[]"),
            4 => assert_eq!(frame["output"], "术语引擎普通译文"),
            7 => assert_eq!(frame["output"], "译文"),
            9 | 10 => {
                assert!(frame["error"].is_string());
                assert!(!frame.to_string().contains("private"));
                continue;
            }
            _ => panic!("unexpected frame"),
        }
        for (i, kind) in ["main", "term"].into_iter().enumerate() {
            let current = frame["token_usage"][kind]["total"].as_u64().unwrap();
            assert!(current >= previous[i]);
            previous[i] = current;
        }
    }
    assert_eq!(previous, [20, 20]);
    let hits = replies
        .iter()
        .filter(|reply| reply["cache_hit"] == true || reply["coalesced"] == true)
        .collect::<Vec<_>>();
    assert_eq!(hits.len(), 1);
    assert_ne!(hits[0]["cache_hit"], hits[0]["coalesced"]);
    assert!(matches!(hits[0]["id"].as_u64(), Some(3 | 12)));
    assert_eq!(term.seen.try_iter().count(), 2);
    assert_eq!(body.seen.try_iter().count(), 2);
    let stdout = String::from_utf8(bytes).unwrap();
    assert!(!stdout.contains("secret-test-key"));
    assert!(!stdout.contains("do not leak this"));
}

#[test]
fn pipe_rejects_invalid_settings_and_provider_diagnostics_safely() {
    let home = TempDir::new().unwrap();
    let mut bytes = Vec::new();
    let bad =
        br#"{"settings":{"translate_engine_settings":{"translate_engine_type":"verysecret"}}}"#;
    let result = pipe::serve(&bad[..], &mut bytes, Some(home.path())).unwrap_err();
    assert!(!result.to_string().contains("verysecret"));
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("verysecret"));
    assert_eq!(pipe_output(&bytes)[0]["type"], "error");

    let server = Mock::new(|_, _| response(401, "verysecret"));
    let lines = format!(
        "{}\n{}\n{}\n",
        json!({"settings":server.openai()}),
        json!({"id":41,"kind":"prompt","text":"prompt"}),
        json!({"id":42,"kind":"term","text":"disabled"})
    );
    bytes.clear();
    pipe::serve(lines.as_bytes(), &mut bytes, Some(home.path())).unwrap();
    let replies = pipe_output(&bytes);
    assert_eq!(replies[0]["term_supports_prompt"], false);
    assert_eq!(replies[0]["supports_term_text"], false);
    assert_eq!(replies.len(), 3);
    assert!(replies[1..].iter().all(|line| line["error"].is_string()));
    assert_eq!(server.seen.try_iter().count(), 1);
    let stdout = String::from_utf8(bytes).unwrap();
    assert!(!stdout.contains("secret-test-key"));
    assert!(!stdout.contains("verysecret"));
}

#[test]
fn pipe_limits_frames_and_recovers_the_next_record_without_network() {
    use std::io::{BufReader, Read};
    let home = TempDir::new().unwrap();
    let boot = format!(
        "{}\n",
        json!({"settings":settings(json!({"translate_engine_type":"Google"}))})
    );
    let input = boot
        .as_bytes()
        .chain(std::io::repeat(b'X').take(16 * 1024 * 1024 + 200))
        .chain(&b"\n\xff\n{\"id\":-1}\n{\"id\":0,\"kind\":\"text\",\"text\":\"123.4\"}\n"[..]);
    let mut bytes = Vec::new();
    pipe::serve(BufReader::new(input), &mut bytes, Some(home.path())).unwrap();
    let replies = pipe_output(&bytes);
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["supports_prompt"], false);
    assert!(
        replies[1..4]
            .iter()
            .all(|frame| frame["id"].is_null() && frame["error"].is_string())
    );
    assert_eq!(replies[4]["output"], "123.4");
}

#[test]
fn pipe_can_cancel_inflight_work_on_eof() {
    use std::io::{self, BufReader, Read};
    struct EofOnRequest(Receiver<()>);
    impl Read for EofOnRequest {
        fn read(&mut self, _bytes: &mut [u8]) -> io::Result<usize> {
            self.0
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| io::ErrorKind::TimedOut)?;
            Ok(0)
        }
    }
    let home = TempDir::new().unwrap();
    let (tx, started) = mpsc::channel();
    let done = Arc::new(AtomicBool::new(false));
    let signal = done.clone();
    let server = Mock::new(move |_, _| {
        let _ = tx.send(());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !signal.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        response(200, completion("late response"))
    });
    let lines = format!(
        "{}\n{}\n",
        json!({"settings":server.openai(),"cancel_on_eof":true}),
        json!({"id":0,"kind":"text","text":"hello"})
    );
    let input = BufReader::new(lines.as_bytes().chain(EofOnRequest(started)));
    let mut bytes = Vec::new();
    let result = pipe::serve(input, &mut bytes, Some(home.path()));
    done.store(true, Ordering::Relaxed);
    result.unwrap();
    let replies = pipe_output(&bytes);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["type"], "ready");
}

#[test]
fn explicit_quota_and_credential_codes_end_the_channel_without_retry() {
    for (status, code, expected) in [
        (429, "insufficient_quota", "PaymentRequiredError"),
        (200, "invalid_api_key", "AuthenticationError"),
        (400, "account_deactivated", "PermissionDeniedError"),
    ] {
        let server = Mock::new(move |index, _| {
            if index > 0 {
                return response(200, completion("unexpected retry"));
            }
            response(
                status,
                json!({"error":{"code":code, "message":"sensitive-key"}}).to_string(),
            )
        });
        let (adapter, events) = backend(&server.openai());
        for _ in 0..2 {
            let error = adapter.translate("text", true).unwrap_err();
            assert_eq!(error.error_type, expected);
            assert!(!error.message.contains("sensitive-key"));
        }
        assert_eq!(server.seen.try_iter().count(), 1);
        let event = events.try_recv().unwrap();
        assert!(!event.to_string().contains("sensitive-key"));
        assert!(events.try_recv().is_err());
    }

    let server = Mock::answer(r#"{"Response":{"Error":{"Code":"AuthFailure.SignatureFailure"}}}"#);
    let (mut adapter, _) = backend(&settings(json!({
        "translate_engine_type":"TencentMechineTranslation",
        "tencentcloud_secret_id":"sample-id","tencentcloud_secret_key":"sample-key"
    })));
    server.redirect(&mut adapter);
    for _ in 0..2 {
        assert_eq!(
            adapter.translate("text", true).unwrap_err().error_type,
            "AuthenticationError"
        );
    }
    assert_eq!(server.seen.try_iter().count(), 1);

    let server = Mock::new(|_, _| response(456, "quota exhausted"));
    let (mut adapter, _) = backend(&settings(
        json!({"translate_engine_type":"DeepL","deepl_auth_key":"sample:fx"}),
    ));
    server.redirect(&mut adapter);
    for _ in 0..2 {
        assert_eq!(
            adapter.translate("text", true).unwrap_err().error_type,
            "PaymentRequiredError"
        );
    }
    assert_eq!(server.seen.try_iter().count(), 1);
}

#[test]
fn ollama_negative_num_predict_uses_input_length_in_unicode_scalars() {
    let server = Mock::answer(r#"{"message":{"content":"译文"},"done":true}"#);
    let (adapter, _) = backend(&settings(json!({
        "translate_engine_type":"Ollama",
        "ollama_host":server.base,
        "num_predict":-1,
    })));
    assert_eq!(adapter.translate("中文 A", true).unwrap(), "译文");
    assert_eq!(server.next().json()["options"]["num_predict"], 20);
}

#[test]
fn term_text_uses_the_term_budget_but_translates_instead_of_extracting() {
    let home = TempDir::new().unwrap();
    let body = Mock::answer(&completion("wrong channel"));
    let terms = Mock::new(|_, req| {
        let request = req.json();
        let input = &request["messages"][0];
        let content = if input["role"] == "system" {
            r#"{"translation":"普通译文"}"#
        } else {
            r#"[{"src":"boundary condition","tgt":"边界条件"}]"#
        };
        response(200, completion(content))
    });
    let mut config = body.openai();
    let tr = &mut config["translation"];
    tr["no_auto_extract_glossary"] = json!(false);
    tr["ignore_cache"] = json!(false);
    tr["custom_system_prompt"] = json!("Translator role");
    tr["term_qps"] = json!(20);
    tr["term_pool_max_workers"] = json!(1);
    config["term_extraction_engine_settings"] = terms.openai()["translate_engine_settings"].clone();
    config["term_extraction_engine_settings"]["openai_enable_json_mode"] = json!(true);
    let (adapter, events) = backend_at(&config, &json!({}), home.path());
    let initial_body = adapter.budget.gate(Some(Kind::Body));
    let (spacing, max, before) = adapter.budget.gate(Some(Kind::Terms));
    assert_eq!((spacing, max), (Duration::from_millis(50), 1));
    let sample = "boundary condition";
    for _ in 0..2 {
        assert_eq!(
            adapter
                .translate_text(Kind::Terms, sample, false, true)
                .unwrap(),
            r#"{"translation":"普通译文"}"#
        );
    }
    let next = adapter.budget.gate(Some(Kind::Terms)).2;
    assert!(next >= before + spacing);
    assert_eq!(
        adapter.llm_translate_terms(sample, false).unwrap(),
        r#"[{"src":"boundary condition","tgt":"边界条件"}]"#
    );
    assert!(adapter.budget.gate(Some(Kind::Terms)).2 >= next + spacing);
    assert_eq!(initial_body, adapter.budget.gate(Some(Kind::Body)));
    let direct = terms.next().json();
    assert_eq!(
        direct["messages"][0],
        json!({"role":"system","content":"Translator role"})
    );
    assert_eq!(
        direct["messages"][1]["content"],
        format_plain_prompt("zh-CN", sample)
    );
    assert_eq!(direct["response_format"]["type"], "json_object");
    let raw = terms.next().json();
    assert_eq!(raw["messages"], json!([{"role":"user","content":sample}]));
    assert_eq!(body.seen.try_iter().count(), 0);
    assert_eq!(terms.seen.try_iter().count(), 0);
    let events = events.try_iter().collect::<Vec<_>>();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|e| e["kind"] == "terminology"));
    let [main, term] = *adapter.usage.lock().unwrap();
    assert_eq!((main.total, term.total), (0, 20));
}

#[test]
fn pipe_plain_json_mode_is_sent_and_isolated_from_plain_text_cache() {
    let home = TempDir::new().unwrap();
    let server = Mock::new(|_, req| {
        let json_mode = req.json()["response_format"]["type"] == "json_object";
        response(
            200,
            completion(if json_mode {
                r#"{"answer":"译文"}"#
            } else {
                "普通译文"
            }),
        )
    });
    let mut config = server.openai();
    config["translation"]["ignore_cache"] = json!(false);
    config["translation"]["pool_max_workers"] = json!(3);
    config["translate_engine_settings"]["openai_enable_json_mode"] = json!(true);
    let mut input = format!("{}\n", json!({"settings":config}));
    for (id, flag) in [true, false, true, false].into_iter().enumerate() {
        input.push_str(&json!({"id":id,"kind":"text","text":"same","json_mode":flag}).to_string());
        input.push('\n');
    }
    let mut bytes = Vec::new();
    pipe::serve(input.as_bytes(), &mut bytes, Some(home.path())).unwrap();
    let replies = pipe_output(&bytes);
    assert_eq!(replies.len(), 5);
    for frame in &replies[1..] {
        let expected = if frame["id"].as_u64().unwrap() % 2 == 0 {
            r#"{"answer":"译文"}"#
        } else {
            "普通译文"
        };
        assert_eq!(frame["output"], expected);
    }
    assert_eq!(server.seen.try_iter().count(), 2);
}

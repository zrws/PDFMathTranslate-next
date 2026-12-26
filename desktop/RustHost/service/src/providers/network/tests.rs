use super::*;

/// Keep the production path and query, with all tests pinned to loopback.
/// No environment variable or production setting can override fixed hosts.
impl Network {
    pub(in crate::providers) fn loopback(&mut self, base: &str) -> String {
        let original = self.url.to_string();
        let origin = endpoint(base).unwrap();
        self.url.set_scheme("http").unwrap();
        self.url.set_host(Some("127.0.0.1")).unwrap();
        self.url.set_port(origin.port()).unwrap();
        self.client = client(&self.url, 5.0, HeaderMap::new()).unwrap();
        if let Protocol::Free { alternate, .. } = &mut self.protocol {
            *alternate = endpoint(&format!("{base}/backup")).unwrap();
        }
        original
    }
}

#[test]
fn service_deadlines_match_the_original_clients_and_respect_overrides() {
    let detail = json!({
        "openai_api_key":"test", "openai_model":"local",
        "azure_openai_base_url":"http://127.0.0.1:1", "azure_openai_api_key":"test",
        "siliconflow_api_key":"test", "qwenmt_api_key":"test",
        "xinference_host":"http://127.0.0.1:1",
    });
    for (service, expected) in [
        ("OpenAI", 600.0),
        ("AzureOpenAI", 600.0),
        ("SiliconFlow", 600.0),
        ("QwenMt", 600.0),
        ("Ollama", 600.0),
        ("SiliconFlowFree", 100.0),
        ("Xinference", 60.0),
        ("Google", 60.0),
    ] {
        let (net, _) = Network::new(service, &detail, "en", "zh-CN").unwrap();
        assert_eq!(net.protocol.timeout_seconds(None), expected, "{service}");
        assert_eq!(net.protocol.timeout_seconds(Some(0.25)), 0.25, "{service}");
    }
    let invalid =
        json!({"openai_api_key":"test", "openai_model":"local", "openai_timeout":"86401"});
    assert!(Network::new("OpenAI", &invalid, "en", "zh-CN").is_err());
}

#[test]
fn malformed_endpoints_fail_closed_without_printing_secrets() {
    for address in [
        "",
        "file:///tmp/private",
        "https://id:private@local",
        "https://example.org/a?key=private",
        "https://example.org/#private",
        "https://invalid.\nprivate",
        "http://invalid\\private",
    ] {
        let detail =
            json!({"openai_compatible_base_url":address,"openai_compatible_api_key":"private"});
        let err = Network::new("OpenAICompatible", &detail, "en", "zh")
            .err()
            .unwrap();
        assert!(!err.to_string().contains("private"));
    }
    assert!(Network::new("Unknown", &Value::Null, "en", "zh").is_err());
    assert!(Network::new("DeepL", &json!({"deepl_auth_key":"s"}), "en", "unsupported").is_err());
    assert!(
        Network::new(
            "QwenMt",
            &json!({"qwenmt_model":"other","qwenmt_api_key":"s"}),
            "en",
            "zh"
        )
        .is_err()
    );
    assert!(Network::new("OpenAI", &json!({"openai_api_key":"s\r\nFoo"}), "en", "zh").is_err());
}

#[test]
fn opencode_session_is_scoped_to_the_exact_host() {
    for host in ["opencode.ai", "opencode.ai.example.org"] {
        let detail = json!({"openai_api_key":"key","openai_base_url":format!("https://{host}/v1/chat/completions/")});
        let (net, _) = Network::new("OpenAI", &detail, "en", "zh").unwrap();
        assert_eq!(net.url.path(), "/v1/chat/completions");
        let Protocol::Chat { session, .. } = net.protocol else {
            panic!()
        };
        if host == "opencode.ai" {
            assert_eq!(
                session
                    .unwrap()
                    .strip_prefix("pdfmathtranslate-")
                    .unwrap()
                    .len(),
                32
            );
        } else {
            assert!(session.is_none());
        }
    }
}

#[test]
fn sdk_billing_context_is_private_to_the_official_origin() -> Result<()> {
    let official = endpoint("https://api.openai.com:443/v1/chat/completions")?;
    let (headers, scope) = openai_identity("OpenAI", &official, |name| Some(name.to_owned()))?;
    assert_eq!(headers["openai-organization"], "OPENAI_ORG_ID");
    assert_eq!(headers["openai-project"], "OPENAI_PROJECT_ID");
    assert!(headers["openai-project"].is_sensitive());
    let account = scope.unwrap();
    assert!(!account.contains("OPENAI"));
    assert_eq!(openai_identity("OpenAI", &official, |_| None)?.1, None);
    assert_ne!(
        openai_identity("OpenAI", &official, |_| Some("other".into()))?
            .1
            .as_deref(),
        Some(account.as_str())
    );
    assert!(openai_identity("OpenAI", &official, |_| Some("bad\r\nx: private".into())).is_err());
    for (service, address) in [
        ("OpenAI", "http://api.openai.com/v1"),
        ("OpenAI", "https://api.openai.com:8443/v1"),
        ("OpenAI", "https://api.openai.com.example.org/v1"),
        ("OpenAI", "http://127.0.0.1/v1"),
        ("OpenAICompatible", "https://api.openai.com/v1"),
        ("AzureOpenAI", "https://api.openai.com/v1"),
    ] {
        let (headers, scope) = openai_identity(service, &endpoint(address)?, |_| {
            panic!("unexpected env read")
        })?;
        assert!(headers.is_empty());
        assert!(scope.is_none());
    }
    Ok(())
}

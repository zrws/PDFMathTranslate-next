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
        self.client = client(&self.url, 5.0).unwrap();
        if let Protocol::Free { alternate, .. } = &mut self.protocol {
            *alternate = endpoint(&format!("{base}/backup")).unwrap();
        }
        original
    }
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

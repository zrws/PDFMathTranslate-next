//! Tencent Cloud TMT TextTranslate, matching the TC3 signing fields used
//! by the Python SDK. Serialize once and send precisely the signed bytes.
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::RequestBuilder;
use sha2::{Digest, Sha256};

const HOST: &str = "tmt.tencentcloudapi.com";
const CONTENT_TYPE: &str = "application/json; charset=utf-8";

fn authorization(id: &str, secret: &str, time: DateTime<Utc>, payload: &[u8]) -> String {
    fn sign(key: &[u8], message: &str) -> [u8; 32] {
        let mut hmac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
        hmac.update(message.as_bytes());
        hmac.finalize().into_bytes().into()
    }
    let date = time.format("%Y-%m-%d").to_string();
    let scope = format!("{date}/tmt/tc3_request");
    let canonical = format!(
        "POST\n/\n\ncontent-type:{CONTENT_TYPE}\nhost:{HOST}\n\ncontent-type;host\n{:x}",
        Sha256::digest(payload)
    );
    let message = format!(
        "TC3-HMAC-SHA256\n{}\n{scope}\n{:x}",
        time.timestamp(),
        Sha256::digest(canonical.as_bytes())
    );
    let date_key = sign(format!("TC3{secret}").as_bytes(), &date);
    let service_key = sign(&date_key, "tmt");
    let signing_key = sign(&service_key, "tc3_request");
    let signature: String = sign(&signing_key, &message)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!(
        "TC3-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders=content-type;host, Signature={signature}"
    )
}

pub(super) fn request(req: RequestBuilder, id: &str, key: &str, body: String) -> RequestBuilder {
    let time = Utc::now();
    req.header(
        "Authorization",
        authorization(id, key, time, body.as_bytes()),
    )
    .header("Host", HOST)
    .header("Content-Type", CONTENT_TYPE)
    .header("X-TC-Action", "TextTranslate")
    .header("X-TC-Version", "2018-03-21")
    .header("X-TC-Timestamp", time.timestamp().to_string())
    .header("X-TC-Region", "ap-beijing")
    .body(body)
}

#[cfg(test)]
#[test]
fn matches_tencent_sdk_tc3() {
    let payload = br#"{"ProjectId":0,"Source":"en","SourceText":"Hello","Target":"zh"}"#;
    let time = DateTime::from_timestamp(1704067200, 0).unwrap();
    let header = authorization("test-id", "test-only-secret", time, payload);
    assert_eq!(
        header,
        "TC3-HMAC-SHA256 Credential=test-id/2024-01-01/tmt/tc3_request, SignedHeaders=content-type;host, Signature=a912641aa22a5beb16cea0acbcb90099aa55fb86a22fde6d8f5068ab729d0a24"
    );
}

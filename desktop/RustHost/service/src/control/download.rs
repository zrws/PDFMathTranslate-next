//! Explicit fallback for public PDFs that a browser cannot import via CORS.
//! Only registered on the local Web router. Never reuse provider credentials,
//! proxy settings, cookies or browser headers. URLs can contain signed queries.
use super::{ApiError, ApiResult, App, Json, Object, Reply, State, documents, file_info, text};
use futures_util::TryStreamExt;
use percent_encoding::percent_decode_str;
use reqwest::{
    Client, StatusCode, Url,
    dns::{Addrs, Name, Resolve, Resolving},
    header::{ACCEPT, LOCATION},
};
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use tokio::{sync::Semaphore, time::timeout};

const BAD_LINK: &str = "请输入公开的 HTTPS 文档链接。";
const UNAVAILABLE: &str = "网站未能提供文档。";
const TOO_LARGE: &str = "PDF 不能超过 100 MB。";

fn valid(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.as_str().len() <= 8192
        && url.domain().is_some_and(|name| {
            name.contains('.')
                && name.len() <= 253
                && name.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
                && !matches!(
                    name.rsplit('.').next(),
                    Some("localhost" | "local" | "lan" | "internal" | "home" | "onion" | "arpa")
                )
        })
}

// Global unicast only. Also exclude transition/translation and documentation
// prefixes, benchmarking ranges and the entire IPv4 protocol-assignment block.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18..=19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

struct PublicDns;

impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            // Filter at the connector, not in a separate preflight lookup.
            // Absolute names prevent accidental local DNS search suffixes.
            let name = format!("{}.", name.as_str());
            let addresses: Vec<SocketAddr> = tokio::net::lookup_host((name, 443))
                .await?
                .filter(|addr| public(addr.ip()))
                .take(16)
                .collect();
            if addresses.is_empty() {
                return Err(std::io::Error::from(std::io::ErrorKind::AddrNotAvailable).into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

fn checked(mut url: Url) -> ApiResult<Url> {
    url.set_fragment(None);
    if valid(&url) {
        Ok(url)
    } else {
        Err(ApiError::bad(BAD_LINK))
    }
}

fn redirect(url: &Url, location: &str) -> ApiResult<Url> {
    checked(url.join(location).map_err(|_| ApiError::bad(BAD_LINK))?)
}

fn unavailable<E>(_: E) -> ApiError {
    // A reqwest error may contain a full, signed URL.
    ApiError::bad(UNAVAILABLE)
}

async fn fetch(url: Url) -> ApiResult<reqwest::Response> {
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .dns_resolver(PublicDns)
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .build()
        .map_err(unavailable)?;
    follow(url, |next| {
        let request = client
            .get(next)
            .header(ACCEPT, "application/pdf, application/octet-stream;q=0.9");
        async move { request.send().await.map_err(unavailable) }
    })
    .await
}

async fn follow<F, Fut>(mut url: Url, mut get: F) -> ApiResult<reqwest::Response>
where
    F: FnMut(Url) -> Fut,
    Fut: Future<Output = ApiResult<reqwest::Response>>,
{
    for _ in 0..=5 {
        let response = get(url.clone()).await?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|h| h.to_str().ok())
                .ok_or_else(|| ApiError::bad(UNAVAILABLE))?;
            url = redirect(&url, location)?;
            continue;
        }
        if response.status() != StatusCode::OK {
            return Err(ApiError::bad(UNAVAILABLE));
        }
        if response
            .content_length()
            .is_some_and(|n| n > documents::MAX_PDF as u64)
        {
            return Err(ApiError::large(TOO_LARGE));
        }
        return Ok(response);
    }
    Err(ApiError::bad(UNAVAILABLE))
}

pub(super) async fn import(State(app): State<App>, Object(body): Object) -> Reply {
    static ACTIVE: Semaphore = Semaphore::const_new(1);
    let _slot = ACTIVE
        .try_acquire()
        .map_err(|_| ApiError::conflict("正在下载 PDF…"))?;
    let url = checked(Url::parse(text(&body["url"])).map_err(|_| ApiError::bad(BAD_LINK))?)?;
    // Use only the original path. A temporary redirect can have a secret in
    // its path, and a remote Content-Disposition header is not a local name.
    let label = url
        .path_segments()
        .and_then(|mut p| p.next_back())
        .unwrap_or_default();
    let label = percent_decode_str(label).decode_utf8_lossy().into_owned();
    timeout(Duration::from_secs(90), async move {
        let stream = fetch(url).await?.bytes_stream().map_err(unavailable);
        let Json(item) = documents::download_pdf(app, &label, stream).await?;
        Ok(Json(file_info(&item)))
    })
    .await
    .map_err(|_| ApiError::bad("下载超时，请下载到本机后导入。"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_redirect_cannot_turn_a_download_into_an_internal_request() {
        use axum::http::Response;
        let start = Url::parse("https://papers.example.org/a?sig=private").unwrap();
        for (next, expected, count) in [
            ("//mirror.example.org/x", true, 2),
            ("/files/paper.pdf", true, 2),
            ("//localhost/internal", false, 1),
            ("//10.0.1.8/path", false, 1),
            ("http://a.example.org/b", false, 1),
            ("/loop", false, 6),
        ] {
            let mut requests = Vec::new();
            let response = follow(start.clone(), |url| {
                requests.push(url);
                let res = if requests.len() == 1 || next == "/loop" {
                    Response::builder()
                        .status(302)
                        .header(LOCATION, next)
                        .body("")
                        .unwrap()
                } else {
                    Response::builder().body("%PDF-1.7").unwrap()
                };
                std::future::ready(Ok(reqwest::Response::from(res)))
            })
            .await;
            assert_eq!(requests.len(), count);
            assert_eq!(response.is_ok(), expected);
            assert!(requests.iter().skip(1).all(|u| u.query().is_none()));
            if let Ok(ok) = response {
                assert_eq!(ok.bytes().await.unwrap().as_ref(), b"%PDF-1.7");
            }
        }
    }

    #[test]
    fn address_policy_is_applied_to_the_socket_destination() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.1.1",
            "169.254.1.5",
            "172.31.8.2",
            "192.168.1.2",
            "192.0.2.4",
            "192.88.99.5",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.10",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::1",
            "fd00::1",
            "fe80::1",
            "2001::1",
            "2001:db8::1",
            "2002::1",
            "3fff:20::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn validates_every_hop_and_omits_fragments() {
        let base =
            checked(Url::parse("https://papers.example.org/paper.pdf#page=3").unwrap()).unwrap();
        assert_eq!(base.fragment(), None);
        assert_eq!(redirect(&base, "next.pdf").unwrap().path(), "/next.pdf");
        assert!(redirect(&base, "https://mirror.example.org/article?id=1").is_ok());
        for invalid in [
            "file:///tmp/x.pdf",
            "http://example.org",
            "//example.org:4443/",
            "//localhost/",
            "https://a.internal",
            "//a.local/",
            "//h.home.arpa",
            "https://127.1",
            "https://2130706433",
            "https://[::1]",
            "https://[::ffff:127.0.0.1]",
            "https://user:pass@example.org/",
            "https://missing-label..org/",
        ] {
            assert!(redirect(&base, invalid).is_err(), "{invalid}");
        }
    }
}

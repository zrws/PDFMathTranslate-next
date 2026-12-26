//! Loopback is a transport, not a trust boundary. Bind each request to the
//! launched listener, validate its origin, and never put the bearer in URLs.
use super::{ApiError, ApiResult, App};
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::Response,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

pub(super) struct Auth {
    host: String,
    origin: String,
    bearer: String,
    tickets: Mutex<HashMap<String, Instant>>,
}

impl Auth {
    pub(super) fn new(port: u16, token: &str) -> Self {
        let host = format!("127.0.0.1:{port}");
        Self {
            origin: format!("http://{host}"),
            host,
            bearer: format!("Bearer {token}"),
            tickets: Mutex::new(HashMap::new()),
        }
    }

    fn ticket(&self) -> ApiResult<Value> {
        let mut tickets = self.tickets.lock().unwrap();
        let now = Instant::now();
        tickets.retain(|_, expires| *expires >= now);
        if tickets.len() >= 32 {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "连接请求过多，请稍后重试。",
            ));
        }
        let id = Uuid::new_v4().simple().to_string();
        tickets.insert(id.clone(), now + Duration::from_secs(10));
        Ok(json!({"ticket":id,"expires_in":10}))
    }

    pub(super) fn origin(&self, headers: &HeaderMap) -> ApiResult<()> {
        let mut host = headers.get_all(header::HOST).iter();
        let mut origin = headers.get_all(header::ORIGIN).iter();
        if host
            .next()
            .is_none_or(|v| v.as_bytes() != self.host.as_bytes())
            || host.next().is_some()
            || origin
                .next()
                .is_some_and(|v| v.as_bytes() != self.origin.as_bytes())
            || origin.next().is_some()
        {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "请求来源不受许可。"));
        }
        Ok(())
    }

    fn check(&self, headers: &HeaderMap, ticket: Option<&str>) -> ApiResult<()> {
        self.origin(headers)?;
        let mut auth = headers.get_all(header::AUTHORIZATION).iter();
        if auth
            .next()
            .is_some_and(|v| bool::from(v.as_bytes().ct_eq(self.bearer.as_bytes())))
            && auth.next().is_none()
        {
            return Ok(());
        }
        if let Some(ticket) = ticket
            && self
                .tickets
                .lock()
                .unwrap()
                .remove(ticket)
                .is_some_and(|until| until >= Instant::now())
        {
            return Ok(());
        }
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "本次应用会话已失效，请重新启动服务。",
        ))
    }
}

pub(super) async fn authorize(
    State(app): State<App>,
    request: Request,
    next: Next,
) -> ApiResult<Response> {
    let ticket = if request.uri().path() == "/api/events" {
        request
            .uri()
            .query()
            .unwrap_or("")
            .split('&')
            .find_map(|p| p.strip_prefix("ticket="))
    } else {
        None
    };
    app.auth.check(request.headers(), ticket)?;
    Ok(next.run(request).await)
}

pub(super) async fn ticket(State(app): State<App>) -> ApiResult<Json<Value>> {
    app.auth.ticket().map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_bearer_and_single_use_tickets() {
        let auth = Auth::new(32123, "private");
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:32123".parse().unwrap());
        assert_eq!(
            auth.check(&h, None).unwrap_err().status,
            StatusCode::UNAUTHORIZED
        );
        let pass = auth.ticket().unwrap();
        let ticket = pass["ticket"].as_str();
        h.insert(header::ORIGIN, "http://unexpected".parse().unwrap());
        assert_eq!(
            auth.check(&h, ticket).unwrap_err().status,
            StatusCode::FORBIDDEN
        );
        h.remove(header::ORIGIN);
        assert!(auth.check(&h, ticket).is_ok());
        assert!(auth.check(&h, ticket).is_err());
        h.insert(header::AUTHORIZATION, "Bearer private".parse().unwrap());
        assert!(auth.check(&h, None).is_ok());
        h.append(header::HOST, "spoofed".parse().unwrap());
        assert!(auth.check(&h, None).is_err());
    }
}

//! 本机 `127.0.0.1` 临时本地安全代理：
//! 子进程仅接触单次内存随机本地令牌，转发至云渡网关时替换为真实加密 API Key 并注入 `X-Yundu-Run-Id`。

use axum::{
    body::{to_bytes, Body},
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;
use std::{collections::HashMap, net::SocketAddr, sync::Arc};
use tokio::sync::RwLock;
use uuid::Uuid;

#[derive(Clone)]
struct RunRoute {
    run_id: Uuid,
    local_token: String,
    real_api_key: String,
    target_base_url: String,
}

#[derive(Clone)]
pub struct LoopbackProxy {
    addr: SocketAddr,
    routes: Arc<RwLock<HashMap<Uuid, RunRoute>>>,
    client: reqwest::Client,
}

impl LoopbackProxy {
    pub async fn start() -> anyhow::Result<Self> {
        let routes = Arc::new(RwLock::new(HashMap::new()));
        let client = reqwest::Client::builder().no_proxy().build()?;
        let state = ProxyState {
            routes: routes.clone(),
            client: client.clone(),
        };
        let app = Router::new()
            .route("/r/{run_id}/{*rest}", any(forward))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            addr,
            routes,
            client,
        })
    }

    pub async fn register_run(
        &self,
        run_id: Uuid,
        real_api_key: String,
        target_base_url: String,
    ) -> (String, String) {
        let mut buf = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut buf);
        let local_token = format!("ydlocal_{}", URL_SAFE_NO_PAD.encode(buf));
        let clean_target = target_base_url.trim_end_matches('/').to_owned();
        {
            let mut guard = self.routes.write().await;
            guard.insert(
                run_id,
                RunRoute {
                    run_id,
                    local_token: local_token.clone(),
                    real_api_key,
                    target_base_url: clean_target,
                },
            );
        }
        let local_base = format!("http://{}/r/{run_id}", self.addr);
        (local_base, local_token)
    }

    pub async fn unregister_run(&self, run_id: Uuid) {
        let mut guard = self.routes.write().await;
        guard.remove(&run_id);
    }

    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }
}

#[derive(Clone)]
struct ProxyState {
    routes: Arc<RwLock<HashMap<Uuid, RunRoute>>>,
    client: reqwest::Client,
}

fn extract_local_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let mut parts = auth.splitn(2, char::is_whitespace);
        if let (Some(scheme), Some(tok)) = (parts.next(), parts.next()) {
            if scheme.eq_ignore_ascii_case("bearer") && !tok.trim().is_empty() {
                return Some(tok.trim());
            }
        }
    }
    headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn forward(
    State(state): State<ProxyState>,
    Path((run_id, rest)): Path<(Uuid, String)>,
    request: Request,
) -> Response {
    let route = {
        let guard = state.routes.read().await;
        guard.get(&run_id).cloned()
    };
    let Some(route) = route else {
        return (
            StatusCode::UNAUTHORIZED,
            "unknown or expired local run proxy",
        )
            .into_response();
    };
    let Some(token) = extract_local_token(request.headers()) else {
        return (StatusCode::UNAUTHORIZED, "missing local run token").into_response();
    };
    if token != route.local_token {
        return (StatusCode::UNAUTHORIZED, "invalid local run token").into_response();
    }

    let method = request.method().clone();
    let query = request
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let target_url = if route.target_base_url.ends_with("/v1") && rest.starts_with("v1/") {
        format!(
            "{}/{}{query}",
            route.target_base_url.trim_end_matches("/v1"),
            rest
        )
    } else {
        format!("{}/{rest}{query}", route.target_base_url)
    };

    let mut out_headers = HeaderMap::new();
    for (name, value) in request.headers() {
        let lower = name.as_str();
        if matches!(
            lower,
            "host"
                | "authorization"
                | "x-api-key"
                | "x-yundu-run-id"
                | "content-length"
                | "connection"
                | "transfer-encoding"
        ) {
            continue;
        }
        out_headers.append(name.clone(), value.clone());
    }
    if let Ok(val) = HeaderValue::from_str(&format!("Bearer {}", route.real_api_key)) {
        out_headers.insert(header::AUTHORIZATION, val);
    }
    if request.headers().contains_key("x-api-key") {
        if let Ok(val) = HeaderValue::from_str(&route.real_api_key) {
            out_headers.insert(header::HeaderName::from_static("x-api-key"), val);
        }
    }
    if let Ok(val) = HeaderValue::from_str(&route.run_id.to_string()) {
        out_headers.insert(header::HeaderName::from_static("x-yundu-run-id"), val);
    }

    let body_bytes = match to_bytes(request.into_body(), 32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::BAD_REQUEST, "failed reading body").into_response(),
    };

    let resp = match state
        .client
        .request(method, &target_url)
        .headers(out_headers)
        .body(body_bytes)
        .send()
        .await
    {
        Ok(r) => r,
        Err(err) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("gateway unreachable: {err}"),
            )
                .into_response();
        }
    };

    let status = resp.status();
    let mut builder = Response::builder().status(status);
    if let Some(headers_mut) = builder.headers_mut() {
        for (name, value) in resp.headers() {
            if matches!(
                name.as_str(),
                "transfer-encoding" | "connection" | "keep-alive"
            ) {
                continue;
            }
            headers_mut.append(name.clone(), value.clone());
        }
    }
    builder
        .body(Body::from_stream(resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

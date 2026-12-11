//! # api-http
//!
//! The HTTP request engine behind every REST call (request view, runner,
//! canvas nodes). One pooled reqwest client for the common case; a one-off
//! client when the request needs non-default redirect / TLS / proxy
//! settings. JSON bodies are pretty-printed via `api-json` before return.

use reqwest::{header, redirect, Client, Method};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use api_json::{format_json_internal, FormatOptions};

/// Process-wide pooled client: keep-alive + HTTP/2, 30s default timeout,
/// up to 10 redirects, transparent gzip/brotli/deflate.
///
/// Reused for every request with default settings so repeated calls to the
/// same host skip TCP/TLS setup. Requests needing different redirect, TLS
/// or proxy behaviour get a one-off client instead (see `send_request`),
/// because those are client-level, not request-level, settings in reqwest.
fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .pool_max_idle_per_host(10)
            .pool_idle_timeout(std::time::Duration::from_secs(90))
            .timeout(std::time::Duration::from_secs(30))
            .redirect(redirect::Policy::limited(10))
            .gzip(true)
            .brotli(true)
            .deflate(true)
            .build()
            .expect("Failed to build HTTP client")
    })
}

/// Render-ready response handed back to the UI.
#[derive(Debug, Serialize)]
pub struct HttpResponse {
    /// Numeric status code (`200`).
    pub status: u16,
    /// Canonical reason phrase (`"OK"`), empty if the code is non-standard.
    pub status_text: String,
    /// Response headers. Repeated headers collapse to the last value.
    pub headers: HashMap<String, String>,
    /// Body as text: UTF-8 (lossy if invalid), pretty-printed when JSON
    /// unless `raw_body` was requested.
    pub body: String,
    /// Body size in bytes *before* pretty-printing (what went over the wire,
    /// post-decompression).
    pub size: usize,
    /// Wall time in ms from send until the full body was read.
    pub duration: f64,
    /// `Content-Type` header value, or empty.
    pub content_type: String,
    /// Negotiated protocol, e.g. `"HTTP/1.1"` / `"HTTP/2.0"`.
    pub http_version: String,
    pub timing: RequestTiming,
}

/// Timing breakdown. Only the total today; kept as a struct so DNS / TLS /
/// TTFB phases can be added without changing the response shape.
#[derive(Debug, Serialize)]
pub struct RequestTiming {
    pub total_ms: f64,
}

/// A fully-resolved request: variables already substituted, auth headers
/// already applied by the caller (see `api-auth`).
#[derive(Debug, Deserialize)]
pub struct HttpRequest {
    /// Case-insensitive; GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS.
    pub method: String,
    pub url: String,
    pub headers: HashMap<String, String>,
    /// Raw body text, sent as-is (caller sets `Content-Type`).
    pub body: Option<String>,
    /// Per-request timeout; overrides the pooled client's 30s default.
    pub timeout_ms: Option<u64>,
    /// `Some(false)` disables redirects (forces a one-off client).
    pub follow_redirects: Option<bool>,
    /// Redirect cap (forces a one-off client). Default 10.
    pub max_redirects: Option<usize>,
    /// `Some(false)` accepts invalid TLS certs (forces a one-off client).
    pub verify_ssl: Option<bool>,
    /// Proxy URL for all schemes; empty string means none.
    pub proxy: Option<String>,
    /// Skip JSON pretty-printing and return the body byte-for-byte.
    pub raw_body: Option<bool>,
}

/// Send one HTTP request and return a render-ready [`HttpResponse`].
///
/// Errors are flattened to user-facing strings ("Request timed out",
/// "Connection failed: …") because they're shown verbatim in the UI.
/// A non-2xx status is *not* an error — it's a normal response.
pub async fn send_request(req: HttpRequest) -> Result<HttpResponse, String> {
    let method = match req.method.to_uppercase().as_str() {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PUT" => Method::PUT,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        "HEAD" => Method::HEAD,
        "OPTIONS" => Method::OPTIONS,
        _ => return Err(format!("Unsupported method: {}", req.method)),
    };

    // Determine if we need a custom client (non-default settings)
    let needs_custom_client = req.follow_redirects == Some(false)
        || req.max_redirects.is_some()
        || req.verify_ssl == Some(false)
        || req.proxy.as_ref().map_or(false, |p| !p.is_empty());

    let mut builder = if needs_custom_client {
        let mut cb = Client::builder().gzip(true).brotli(true).deflate(true);

        // Redirect policy
        if req.follow_redirects == Some(false) {
            cb = cb.redirect(redirect::Policy::none());
        } else {
            let max = req.max_redirects.unwrap_or(10);
            cb = cb.redirect(redirect::Policy::limited(max));
        }

        // SSL verification
        if req.verify_ssl == Some(false) {
            cb = cb.danger_accept_invalid_certs(true);
        }

        // Proxy
        if let Some(ref proxy_url) = req.proxy {
            if !proxy_url.is_empty() {
                let proxy =
                    reqwest::Proxy::all(proxy_url).map_err(|e| format!("Invalid proxy: {}", e))?;
                cb = cb.proxy(proxy);
            }
        }

        // Timeout
        if let Some(timeout) = req.timeout_ms {
            cb = cb.timeout(std::time::Duration::from_millis(timeout));
        }

        let custom_client = cb.build().map_err(|e| e.to_string())?;
        custom_client.request(method, &req.url)
    } else {
        let mut b = client().request(method, &req.url);
        // Per-request timeout override on pooled client
        if let Some(timeout) = req.timeout_ms {
            b = b.timeout(std::time::Duration::from_millis(timeout));
        }
        b
    };

    // Set headers
    for (key, value) in &req.headers {
        builder = builder.header(key.as_str(), value.as_str());
    }

    // Set body
    if let Some(body) = &req.body {
        builder = builder.body(body.clone());
    }

    // Send with timing
    let start = Instant::now();
    let response = builder.send().await.map_err(|e| {
        if e.is_timeout() {
            "Request timed out".to_string()
        } else if e.is_connect() {
            format!("Connection failed: {}", e)
        } else {
            e.to_string()
        }
    })?;

    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_string();
    let http_version = format!("{:?}", response.version());

    // Collect headers
    let mut headers = HashMap::new();
    let mut content_type = String::new();
    for (key, value) in response.headers() {
        let v = value.to_str().unwrap_or("").to_string();
        if key == header::CONTENT_TYPE {
            content_type = v.clone();
        }
        headers.insert(key.to_string(), v);
    }

    // Read body
    let body_bytes = response.bytes().await.map_err(|e| e.to_string())?;
    let duration = start.elapsed().as_secs_f64() * 1000.0;
    let size = body_bytes.len();

    // Try to decode as UTF-8, fallback to lossy
    let body = String::from_utf8(body_bytes.to_vec())
        .unwrap_or_else(|_| String::from_utf8_lossy(&body_bytes).to_string());

    // Pretty-print JSON via simd-json engine (skip when raw_body is requested, e.g. tunnel forwarding)
    // Malformed "JSON" falls through untouched rather than failing the request.
    let body = if !req.raw_body.unwrap_or(false) && content_type.contains("json") {
        let opts = FormatOptions {
            indent: Some("2".to_string()),
            highlight: Some(false),
        };
        match format_json_internal(&body, &opts) {
            Ok(result) => result.formatted,
            Err(_) => body,
        }
    } else {
        body
    };

    Ok(HttpResponse {
        status,
        status_text,
        headers,
        body,
        size,
        duration,
        content_type,
        http_version,
        timing: RequestTiming { total_ms: duration },
    })
}

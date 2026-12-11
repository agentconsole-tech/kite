//! Sends flow requests through Kite's HTTP engine (`api-http`), the same one the API client uses.
//! Redirects are never followed, so a sign-in header can't reach another host.

use std::collections::HashMap;

use api_http::{send_request, HttpRequest};
use async_trait::async_trait;
use org_engine::ports::{FlowRequest, FlowResponse, HttpSender};

/// [`HttpSender`] over `api-http`.
#[derive(Debug, Clone, Default)]
pub struct EngineHttp;

#[async_trait]
impl HttpSender for EngineHttp {
    async fn send(&self, req: FlowRequest) -> Result<FlowResponse, String> {
        let headers: HashMap<String, String> = req.headers.into_iter().collect();
        let res = send_request(HttpRequest {
            method: req.method,
            url: req.url,
            headers,
            body: req.body,
            timeout_ms: Some(req.timeout_ms),
            follow_redirects: Some(false),
            max_redirects: None,
            verify_ssl: None,
            proxy: None,
            raw_body: Some(true),
        })
        .await?;
        Ok(FlowResponse {
            status: res.status,
            body: res.body,
        })
    }
}

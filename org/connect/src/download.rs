//! [`HttpsDownloader`](crate::download::HttpsDownloader): `org_engine::ports::Downloader` over reqwest, for
//! channel attachments shared by link (Discord's CDN, a Gmail attachment's
//! signed URL). Only `https://`, a 60 s limit, redirects kept to https, and
//! the body read only up to the size cap (a bigger file is refused, never
//! half-saved).

use std::time::Duration;

use async_trait::async_trait;
use org_engine::ports::Downloader;

/// Downloads over HTTPS with limits.
#[derive(Debug, Clone, Default)]
pub struct HttpsDownloader;

#[async_trait]
impl Downloader for HttpsDownloader {
    async fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        if !url.starts_with("https://") {
            return Err("Only https:// links are downloaded".into());
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|a| {
                if a.url().scheme() == "https" && a.previous().len() < 5 {
                    a.follow()
                } else {
                    a.stop()
                }
            }))
            .build()
            .map_err(|e| e.to_string())?;
        let mut res = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Couldn't download it: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("The link answered {}", res.status()));
        }
        if res.content_length().is_some_and(|n| n > max_bytes) {
            return Err(format!("The file is over {} MB", max_bytes / (1024 * 1024)));
        }
        let mut out = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| format!("The download broke off: {e}"))?
        {
            out.extend_from_slice(&chunk);
            if out.len() as u64 > max_bytes {
                return Err(format!("The file is over {} MB", max_bytes / (1024 * 1024)));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_https_links() {
        assert!(HttpsDownloader
            .download("http://example.com/x", 10)
            .await
            .unwrap_err()
            .contains("https"));
        assert!(HttpsDownloader
            .download("file:///etc/passwd", 10)
            .await
            .is_err());
    }
}

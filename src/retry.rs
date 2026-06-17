use std::future::Future;

use crate::error::BgmError;

#[derive(Debug, Clone)]
pub struct RetryConfig {
    pub max_retries: u32,
    /// Base delay in milliseconds for exponential backoff.
    pub base_delay_ms: u64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay_ms: 1000,
        }
    }
}

/// Execute a request closure with retry logic.
///
/// - 2xx / 3xx: return immediately
/// - 5xx: exponential backoff (base_delay_ms * 2^attempt), up to max_retries
/// - 429: wait Retry-After seconds (default 1s), up to max_retries
/// - 4xx (not 429): return `BgmError::HttpError(status)` immediately, no retry
pub async fn retry_request<F, Fut>(
    make_request: F,
    config: &RetryConfig,
) -> Result<reqwest::Response, BgmError>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    let mut attempt = 0u32;

    loop {
        let response = make_request()
            .await
            .map_err(|e| BgmError::Api(format!("request failed: {e}")))?;

        let status = response.status();

        if status == 429 {
            if attempt >= config.max_retries {
                return Err(BgmError::Api(format!(
                    "rate limited after {} retries",
                    attempt
                )));
            }

            let retry_after_secs = response
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1);

            tracing::warn!(
                attempt = attempt + 1,
                max = config.max_retries,
                retry_after = retry_after_secs,
                "rate limited, waiting"
            );
            tokio::time::sleep(tokio::time::Duration::from_secs(retry_after_secs)).await;
            attempt += 1;
            continue;
        }

        if status.is_server_error() {
            if attempt >= config.max_retries {
                return Err(BgmError::Api(format!(
                    "server error {status} after {attempt} retries"
                )));
            }

            let delay_ms = config.base_delay_ms * (1_u64 << attempt);
            tracing::warn!(
                attempt = attempt + 1,
                max = config.max_retries,
                delay_ms,
                %status,
                "server error, retrying"
            );
            tokio::time::sleep(tokio::time::Duration::from_millis(delay_ms)).await;
            attempt += 1;
            continue;
        }

        if status.is_client_error() {
            let body = response.text().await.unwrap_or_default();
            return Err(BgmError::HttpError { status: status.as_u16(), body });
        }

        return Ok(response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const FAST: RetryConfig = RetryConfig {
        max_retries: 3,
        base_delay_ms: 5,
    };

    #[tokio::test]
    async fn test_200_no_retry() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let url = format!("{}/test", server.uri());
        let result = retry_request(|| client.get(&url).send(), &FAST).await;

        assert!(result.is_ok());
        server.verify().await;
    }

    #[tokio::test]
    async fn test_500_retries_max_times() {
        let server = MockServer::start().await;
        // initial + 3 retries = 4 requests
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(500))
            .expect(4)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let url = format!("{}/test", server.uri());
        let result = retry_request(|| client.get(&url).send(), &FAST).await;

        assert!(result.is_err());
        server.verify().await;
    }

    #[tokio::test]
    async fn test_429_retry_after_header() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(
                ResponseTemplate::new(429).append_header("Retry-After", "0"),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let url = format!("{}/test", server.uri());
        let result = retry_request(|| client.get(&url).send(), &FAST).await;

        assert!(result.is_ok());
        let reqs = server.received_requests().await.unwrap();
        assert_eq!(reqs.len(), 2);
    }

    #[tokio::test]
    async fn test_400_no_retry() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(400))
            .expect(1)
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let url = format!("{}/test", server.uri());
        let result = retry_request(|| client.get(&url).send(), &FAST).await;

        assert!(matches!(result, Err(BgmError::HttpError { status: 400, .. })));
        server.verify().await;
    }

    #[tokio::test]
    async fn test_exponential_backoff_timing() {
        // Use base_delay_ms=20: delays should be 20ms + 40ms + 80ms = 140ms
        let config = RetryConfig {
            max_retries: 3,
            base_delay_ms: 20,
        };

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(3)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let client = reqwest::Client::new();
        let url = format!("{}/test", server.uri());

        let start = std::time::Instant::now();
        let result = retry_request(|| client.get(&url).send(), &config).await;
        let elapsed = start.elapsed();

        assert!(result.is_ok());
        // 20 + 40 + 80 = 140ms; allow some slack
        assert!(
            elapsed.as_millis() >= 120,
            "expected >= 120ms backoff, got {}ms",
            elapsed.as_millis()
        );
    }
}

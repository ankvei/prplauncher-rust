// Copyright (C) 2026 ankvei
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct HttpClientConfig {
    pub user_agent: String,
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub proxy_url: Option<String>,
    pub max_attempts: usize,
    pub initial_retry_delay: Duration,
    pub max_retry_delay: Duration,
    pub https_only: bool,
    pub http_status_as_error: bool,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            user_agent: concat!("prplauncher/", env!("CARGO_PKG_VERSION")).to_owned(),
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            proxy_url: None,
            max_attempts: 4,
            initial_retry_delay: Duration::from_millis(400),
            max_retry_delay: Duration::from_secs(5),
            https_only: true,
            http_status_as_error: true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HttpClientError {
    #[error("request was cancelled")]
    Cancelled,
    #[error("network request failed: {0}")]
    Request(#[from] ureq::Error),
    #[error("invalid proxy configuration: {0}")]
    InvalidProxy(String),
}

pub struct HttpClient {
    agent: ureq::Agent,
    config: HttpClientConfig,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HttpClient")
            .field("user_agent", &self.config.user_agent)
            .field("timeout", &self.config.timeout)
            .field("connect_timeout", &self.config.connect_timeout)
            .field("proxy_configured", &self.config.proxy_url.is_some())
            .field("max_attempts", &self.config.max_attempts)
            .finish()
    }
}

impl HttpClient {
    pub fn new(config: HttpClientConfig) -> Result<Self, HttpClientError> {
        let proxy = config
            .proxy_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map(ureq::Proxy::new)
            .transpose()
            .map_err(|error| HttpClientError::InvalidProxy(error.to_string()))?;
        let agent_config = ureq::Agent::config_builder()
            .timeout_global(Some(config.timeout))
            .timeout_connect(Some(config.connect_timeout))
            .user_agent(config.user_agent.clone())
            .https_only(config.https_only)
            .http_status_as_error(config.http_status_as_error)
            .proxy(proxy)
            .build();
        Ok(Self {
            agent: agent_config.into(),
            config,
        })
    }

    pub fn agent(&self) -> &ureq::Agent {
        &self.agent
    }

    pub fn execute<T>(
        &self,
        mut operation: impl FnMut(&ureq::Agent) -> Result<T, ureq::Error>,
    ) -> Result<T, HttpClientError> {
        self.execute_cancellable(&mut operation, || false)
    }

    pub fn execute_cancellable<T>(
        &self,
        mut operation: impl FnMut(&ureq::Agent) -> Result<T, ureq::Error>,
        mut is_cancelled: impl FnMut() -> bool,
    ) -> Result<T, HttpClientError> {
        let attempts = self.config.max_attempts.max(1);
        let mut delay = self.config.initial_retry_delay;
        let max_delay = self.config.max_retry_delay.max(delay);
        let mut last_error = None;

        for attempt in 0..attempts {
            if is_cancelled() {
                return Err(HttpClientError::Cancelled);
            }
            match operation(&self.agent) {
                Ok(result) => return Ok(result),
                Err(error) if !is_retryable(&error) || attempt + 1 == attempts => {
                    return Err(HttpClientError::Request(error));
                }
                Err(error) => {
                    last_error = Some(error);
                    if wait_cancellable(delay, &mut is_cancelled)? {
                        return Err(HttpClientError::Cancelled);
                    }
                    delay = delay.saturating_mul(2).min(max_delay);
                }
            }
        }

        match last_error {
            Some(error) => Err(HttpClientError::Request(error)),
            None => Err(HttpClientError::Cancelled),
        }
    }
}

impl Default for HttpClient {
    fn default() -> Self {
        // The default configuration has no proxy and uses valid built-in values.
        match Self::new(HttpClientConfig::default()) {
            Ok(client) => client,
            Err(error) => {
                eprintln!("Could not initialize default HTTP client: {error}");
                let config = HttpClientConfig {
                    max_attempts: 1,
                    ..HttpClientConfig::default()
                };
                let fallback = ureq::Agent::config_builder()
                    .timeout_global(Some(config.timeout))
                    .timeout_connect(Some(config.connect_timeout))
                    .user_agent(config.user_agent.clone())
                    .https_only(config.https_only)
                    .http_status_as_error(config.http_status_as_error)
                    .build();
                Self {
                    agent: fallback.into(),
                    config,
                }
            }
        }
    }
}

fn is_retryable(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::StatusCode(status) => *status == 429 || (500..=599).contains(status),
        ureq::Error::Io(_) | ureq::Error::Timeout(_) => true,
        _ => false,
    }
}

fn wait_cancellable(
    delay: Duration,
    is_cancelled: &mut impl FnMut() -> bool,
) -> Result<bool, HttpClientError> {
    let deadline = std::time::Instant::now() + delay;
    while std::time::Instant::now() < deadline {
        if is_cancelled() {
            return Ok(true);
        }
        std::thread::sleep(
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .min(Duration::from_millis(50)),
        );
    }
    Ok(is_cancelled())
}

pub fn default_http_client() -> &'static HttpClient {
    static CLIENT: std::sync::OnceLock<HttpClient> = std::sync::OnceLock::new();
    CLIENT.get_or_init(HttpClient::default)
}

pub fn download_http_client() -> &'static HttpClient {
    static CLIENT: std::sync::OnceLock<HttpClient> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        let config = HttpClientConfig {
            timeout: Duration::from_secs(900),
            connect_timeout: Duration::from_secs(15),
            ..HttpClientConfig::default()
        };
        match HttpClient::new(config) {
            Ok(client) => client,
            Err(error) => {
                eprintln!("Could not initialize download HTTP client: {error}");
                HttpClient::default()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn test_config() -> HttpClientConfig {
        HttpClientConfig {
            user_agent: "prplauncher-test/1".to_owned(),
            timeout: Duration::from_secs(2),
            connect_timeout: Duration::from_secs(1),
            proxy_url: None,
            max_attempts: 3,
            initial_retry_delay: Duration::from_millis(1),
            max_retry_delay: Duration::from_millis(2),
            https_only: false,
            http_status_as_error: true,
        }
    }

    #[test]
    fn retries_server_error_and_returns_success() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("mock server should bind");
        let address = listener.local_addr().expect("mock server has an address");
        let requests = std::sync::Arc::new(AtomicUsize::new(0));
        let server_requests = std::sync::Arc::clone(&requests);
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().expect("mock request should arrive");
                let mut request = [0_u8; 2048];
                let _ = stream.read(&mut request);
                server_requests.fetch_add(1, Ordering::Relaxed);
                let response = if attempt == 0 {
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".as_slice()
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                        .as_slice()
                };
                stream
                    .write_all(response)
                    .expect("mock response should write");
            }
        });
        let client = HttpClient::new(test_config()).expect("client config should be valid");
        let response = client
            .execute(|agent| agent.get(format!("http://{address}/retry")).call())
            .expect("request should retry and succeed");
        assert_eq!(response.status(), 200);
        server.join().expect("mock server should finish");
        assert_eq!(requests.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn cancellation_interrupts_retry_backoff() {
        let client = HttpClient::new(HttpClientConfig {
            initial_retry_delay: Duration::from_secs(1),
            max_retry_delay: Duration::from_secs(1),
            ..test_config()
        })
        .expect("client config should be valid");
        let attempts = AtomicUsize::new(0);
        let error = client
            .execute_cancellable(
                |_| {
                    attempts.fetch_add(1, Ordering::Relaxed);
                    Err::<(), _>(ureq::Error::StatusCode(503))
                },
                || attempts.load(Ordering::Relaxed) > 0,
            )
            .expect_err("backoff should observe cancellation");
        assert!(matches!(error, HttpClientError::Cancelled));
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn invalid_proxy_configuration_is_rejected() {
        let error = HttpClient::new(HttpClientConfig {
            proxy_url: Some("not a proxy URL".to_owned()),
            ..test_config()
        })
        .expect_err("invalid proxy should be reported");
        assert!(matches!(error, HttpClientError::InvalidProxy(_)));
    }
}

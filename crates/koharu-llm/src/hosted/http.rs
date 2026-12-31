//! The HTTP client hosted models go through: rig's own, shared by the process,
//! sending a request that failed for now again, after the wait rig reads from
//! its reply, or a growing one when it names none. rig's own `RetryPolicy`
//! isn't attached: it waits as long as a reply asks, reads no rate-limit
//! reset, and doesn't cover model lists.
//! It also injects custom endpoint headers and process-stable session keys,
//! and for a vendor the user signs in to, puts the sign-in's current
//! credential on each request, so a long-lived model outlives any one token.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use backon::{ExponentialBuilder, Retryable};
use futures::{future::BoxFuture, stream};
use http::{HeaderMap, HeaderName, HeaderValue, Method, header::USER_AGENT, request::Parts};
use rig_core::{
    error::{ErrorReport, ProviderError, RateLimits},
    http_client::{self, BoxedStream, Bytes, HttpClientExt, RequestBody},
};
use rig_reqwest::ReqwestClient;
use serde_json::Value;

use super::config::{SessionKeyLocation, SessionKeyMapping};

/// What a vendor the user signs in to puts on each request: the sign-in's
/// credential, refreshed first when it has expired, and whatever else the
/// vendor's endpoint requires of a signed-in request.
pub(crate) trait SignIn: Send + Sync {
    fn authorize<'a>(&'a self, parts: &'a mut Parts) -> BoxFuture<'a, Result<()>>;
}

#[derive(Clone, Default)]
pub(crate) struct Http {
    client: ReqwestClient,
    sign_in: Option<Arc<dyn SignIn>>,
    headers: HeaderMap,
    session_key: Option<SessionKeyMapping>,
    no_retry: bool,
}

/// A reply is asked for ten times, a second apart, then two, and so on to
/// thirty: an overloaded provider takes minutes to recover, and Gemini CLI asks
/// as often and waits as long (`DEFAULT_RETRY_OPTIONS`,
/// packages/core/src/utils/retry.ts at 60f8082b).
const REPLY: ExponentialBuilder = ExponentialBuilder::new()
    .with_max_delay(Duration::from_secs(30))
    .with_max_times(9);

/// A model list is asked for four times, as the interface waits for it.
const LIST: ExponentialBuilder = ExponentialBuilder::new();

/// rig's own client, for the requests Koharu makes outside rig.
pub(crate) fn reqwest() -> Result<reqwest::Client> {
    ReqwestClient::default()
        .inner()
        .cloned()
        .context("couldn't build the HTTP client")
}

/// The longest wait a request is sent again after, as OpenAI's Python library
/// has it; a reply that asks for more fails with what it says.
const LONGEST_WAIT: Duration = Duration::from_secs(120);

/// The reply `error` holds, when the vendor answered, as rig reads it.
fn reply(error: &http_client::Error) -> Option<ErrorReport> {
    let http_client::Error::InvalidStatusCodeWithDetails {
        status,
        body,
        headers,
    } = error
    else {
        return None;
    };
    let error =
        http_client::Error::non_success_with_details(*status, headers.clone(), body.clone());
    Some(ProviderError::from(error).report())
}

/// Whether a request that failed with `error` may pass sent again: a reply rig
/// calls retryable, or a connection lost before one, even during the handshake.
/// A refused connection, such as a stopped local server, still fails at once.
fn retryable(error: &http_client::Error) -> bool {
    if let Some(reply) = reply(error) {
        return reply.is_retryable();
    }
    let http_client::Error::Transient(source) = error else {
        return false;
    };
    let Some(error) = source.downcast_ref::<reqwest::Error>() else {
        return true;
    };
    if !error.is_connect() || error.is_timeout() {
        return true;
    }
    anyhow::Chain::new(error)
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .any(|cause| {
            // hyper-rustls wraps a direct handshake's I/O error in ErrorKind::Other.
            // Through a CONNECT tunnel reqwest returns the inner error directly.
            let cause = cause
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<io::Error>())
                .unwrap_or(cause);
            matches!(
                cause.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::BrokenPipe
                    | ErrorKind::TimedOut
            )
        })
}

/// The wait before a request that failed with `error` is sent again: what its
/// reply asks for, else until a spent allowance resets, else `backoff`'s.
/// `None`, once `backoff` runs out or the wait is too long, sends it no more.
fn wait(error: &http_client::Error, backoff: Option<Duration>) -> Option<Duration> {
    let backoff = backoff?;
    let now = SystemTime::now();
    let asked = reply(error)
        .and_then(|reply| reply.retry_after(now))
        .or_else(|| reset(error, now))
        .filter(|wait| !wait.is_zero());
    match asked {
        Some(asked) => (asked <= LONGEST_WAIT).then_some(asked),
        None => Some(backoff),
    }
}

/// How long after `now` the allowances `error`'s rate-limit headers say are
/// spent reset. OpenRouter's say so in place of a wait.
fn reset(error: &http_client::Error, now: SystemTime) -> Option<Duration> {
    let limits = RateLimits::from_headers(error.non_success_headers()?, now);
    [limits.requests, limits.tokens]
        .into_iter()
        .flatten()
        .filter(|allowance| allowance.remaining == 0)
        .filter_map(|allowance| allowance.resets_in)
        .max()
}

/// A process-stable session identifier shared across requests in this run.
fn session_id_str() -> &'static str {
    static SESSION: OnceLock<String> = OnceLock::new();
    SESSION.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        format!("koharu-{:x}-{:x}", std::process::id(), nanos)
    })
}

fn session_id_header() -> HeaderValue {
    HeaderValue::from_str(session_id_str()).expect("an ASCII session id")
}

fn ensure_safe_token(label: &str, value: &str) -> Result<()> {
    ensure!(!value.is_empty(), "{label} must not be empty");
    ensure!(
        !value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)),
        "{label} contains an invalid control character"
    );
    Ok(())
}

/// Parses and validates custom endpoint headers and session-key mapping rules.
fn validate_headers(raw: &BTreeMap<String, String>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (name, value) in raw {
        ensure_safe_token("header name", name)?;
        ensure!(
            !value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)),
            "header value for `{name}` contains an invalid control character"
        );
        let parsed_name = HeaderName::from_bytes(name.as_bytes())
            .with_context(|| format!("invalid header name `{name}`"))?;
        let parsed_value = HeaderValue::from_str(value)
            .with_context(|| format!("invalid header value for `{name}`"))?;
        headers.insert(parsed_name, parsed_value);
    }
    Ok(headers)
}

fn validate_session_key(mapping: Option<&SessionKeyMapping>) -> Result<Option<SessionKeyMapping>> {
    let Some(mapping) = mapping else {
        return Ok(None);
    };
    let name = mapping.name.trim();
    match mapping.location {
        SessionKeyLocation::None => Ok(Some(SessionKeyMapping {
            location: SessionKeyLocation::None,
            name: name.to_owned(),
        })),
        SessionKeyLocation::Header => {
            ensure_safe_token("session key header name", name)?;
            HeaderName::from_bytes(name.as_bytes())
                .with_context(|| format!("invalid session key header name `{name}`"))?;
            Ok(Some(SessionKeyMapping {
                location: SessionKeyLocation::Header,
                name: name.to_owned(),
            }))
        }
        SessionKeyLocation::Body => {
            ensure_safe_token("session key body field", name)?;
            Ok(Some(SessionKeyMapping {
                location: SessionKeyLocation::Body,
                name: name.to_owned(),
            }))
        }
    }
}

/// OpenCode Go asks every request for a stable session id and for a client
/// that names itself; without the session it refuses to route the request
/// (HTTP 400 `MissingSessionID`).
fn opencode(parts: &mut Parts) {
    if !parts
        .uri
        .host()
        .is_some_and(|host| host == "opencode.ai" || host.ends_with(".opencode.ai"))
    {
        return;
    }
    parts
        .headers
        .entry(HeaderName::from_static("x-opencode-session"))
        .or_insert_with(session_id_header);
    parts
        .headers
        .entry(USER_AGENT)
        .or_insert_with(|| HeaderValue::from_static(concat!("Koharu/", env!("CARGO_PKG_VERSION"))));
}

/// Validates a base URL string for use with an HTTP(S) provider endpoint.
pub(crate) fn validate_base_url(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    ensure!(!trimmed.is_empty(), "endpoint has no base URL");
    let parsed =
        url::Url::parse(trimmed).with_context(|| format!("invalid base URL `{trimmed}`"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        bail!("base URL must be an http:// or https:// URL");
    }
    Ok(trimmed.to_owned())
}

impl Http {
    /// A client whose requests carry `sign_in`'s credential.
    pub(crate) fn signed_in(sign_in: impl SignIn + 'static) -> Self {
        Self {
            client: ReqwestClient::default(),
            sign_in: Some(Arc::new(sign_in)),
            headers: HeaderMap::new(),
            session_key: None,
            no_retry: false,
        }
    }

    /// A client configured for a user-defined endpoint's headers and session key.
    pub(crate) fn configured(
        headers: &BTreeMap<String, String>,
        session_key: Option<&SessionKeyMapping>,
        no_retry: bool,
    ) -> Result<Self> {
        let headers = validate_headers(headers)?;
        let session_key = validate_session_key(session_key)?;
        Ok(Self {
            client: ReqwestClient::default(),
            sign_in: None,
            headers,
            session_key,
            no_retry,
        })
    }

    /// Applies endpoint headers, session-key injection, `opencode.ai` fallback,
    /// and any sign-in credential to `parts`.
    pub(crate) async fn authorized(&self, mut parts: Parts) -> http_client::Result<Parts> {
        for (name, value) in &self.headers {
            // Do not overwrite an explicit caller User-Agent with a default/preset one.
            if name == USER_AGENT {
                parts
                    .headers
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
            } else {
                parts.headers.insert(name.clone(), value.clone());
            }
        }

        let explicit_none = matches!(
            self.session_key.as_ref().map(|mapping| mapping.location),
            Some(SessionKeyLocation::None)
        );
        if let Some(mapping) = &self.session_key
            && mapping.location == SessionKeyLocation::Header
            && let Ok(name) = HeaderName::from_bytes(mapping.name.as_bytes())
        {
            parts.headers.entry(name).or_insert_with(session_id_header);
        }
        if !explicit_none {
            opencode(&mut parts);
        }
        if let Some(sign_in) = &self.sign_in {
            sign_in
                .authorize(&mut parts)
                .await
                .map_err(http_client::Error::permanent)?;
        }
        Ok(parts)
    }

    /// Injects the session key into a JSON object request body when configured in `Body` mode.
    fn inject_session_body(&self, body: Bytes, method: &Method) -> Bytes {
        let Some(mapping) = &self.session_key else {
            return body;
        };
        if mapping.location != SessionKeyLocation::Body
            || mapping.name.is_empty()
            || body.is_empty()
            || !matches!(*method, Method::POST | Method::PUT | Method::PATCH)
        {
            return body;
        }
        let Ok(mut value) = serde_json::from_slice::<Value>(&body) else {
            return body;
        };
        let Some(object) = value.as_object_mut() else {
            return body;
        };
        if object.contains_key(&mapping.name) {
            return body;
        }
        object.insert(
            mapping.name.clone(),
            Value::String(session_id_str().to_owned()),
        );
        serde_json::to_vec(&value).map(Bytes::from).unwrap_or(body)
    }
}

impl HttpClientExt for Http {
    /// `request` as authorized, sent again while it fails for now (unless
    /// `no_retry` is set). A reply that failed for good comes back a reply,
    /// its body read to the text of its error, for rig to read as it reads
    /// any other.
    fn send(
        &self,
        request: http::Request<RequestBody>,
    ) -> impl Future<Output = http_client::Result<http::Response<BoxedStream>>> + Send + 'static
    {
        let http = self.clone();
        let (parts, body) = request.into_parts();
        let body = match body {
            RequestBody::Bytes(bytes) => {
                RequestBody::Bytes(http.inject_session_body(bytes, &parts.method))
            }
            multipart @ RequestBody::Multipart(_) => multipart,
        };
        let backoff = match parts.method {
            Method::GET => LIST,
            _ => REPLY,
        };
        async move {
            let sent = if http.no_retry {
                let parts = http.authorized(parts).await?;
                let request = http::Request::from_parts(parts, body);
                http_client::reject_non_success(http.client.send(request).await?).await
            } else {
                (|| async {
                    let parts = http.authorized(parts.clone()).await?;
                    let request = http::Request::from_parts(parts, body.clone());
                    http_client::reject_non_success(http.client.send(request).await?).await
                })
                .retry(backoff)
                .when(retryable)
                .adjust(wait)
                .notify(|error, wait| tracing::warn!("{error}; asking again in {wait:?}"))
                .await
            };
            if let Err(http_client::Error::Transient(source)) = &sent
                && let Some(error) = source.downcast_ref::<reqwest::Error>()
                && let Some(cause) = anyhow::Chain::new(error).skip(1).last()
            {
                tracing::warn!(%cause, "hosted model request failed");
            }
            let Err(http_client::Error::InvalidStatusCodeWithDetails {
                status,
                body,
                headers,
            }) = sent
            else {
                return sent;
            };
            let body: BoxedStream = Box::pin(stream::iter([Ok(Bytes::from(body))]));
            let mut response = http::Response::new(body);
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use http::header::AUTHORIZATION;
    use serde_json::json;
    use tokio::{io::AsyncReadExt, net::TcpListener};

    use super::*;

    #[tokio::test]
    async fn retry_interrupted_tls_handshake_but_not_refused_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "https://{}/chat/completions",
            listener.local_addr().unwrap()
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let send = || async {
            let error = client.post(&url).send().await.unwrap_err();
            assert!(error.is_connect());
            rig_reqwest::from_reqwest(error)
        };
        let interrupt = async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut hello = [0; 4096];
            assert!(socket.read(&mut hello).await.unwrap() > 0);
        };
        let (error, ()) = tokio::join!(send(), interrupt);
        assert!(retryable(&error), "{error:?}");
        assert!(!retryable(&send().await));
    }

    #[tokio::test]
    async fn another_providers_request_is_left_alone() {
        let (parts, ()) = http::Request::post("https://example.com")
            .header(AUTHORIZATION, "Bearer key")
            .body(())
            .unwrap()
            .into_parts();
        let parts = Http::default().authorized(parts).await.unwrap();
        assert_eq!(parts.headers[AUTHORIZATION], "Bearer key");
        assert!(!parts.headers.contains_key("x-opencode-session"));
    }

    #[tokio::test]
    async fn opencode_go_requests_carry_a_session_and_a_name() {
        let (parts, ()) =
            http::Request::post("https://opencode.ai/inference/go/openai/v1/chat/completions")
                .header(USER_AGENT, "rig/0.48")
                .body(())
                .unwrap()
                .into_parts();
        let parts = Http::default().authorized(parts).await.unwrap();
        assert!(parts.headers.contains_key("x-opencode-session"));
        // A caller that names itself keeps its own name.
        assert_eq!(parts.headers[USER_AGENT], "rig/0.48");
    }

    #[tokio::test]
    async fn opencode_fallback_is_suppressed_when_session_key_is_none() {
        let http = Http::configured(
            &BTreeMap::new(),
            Some(&SessionKeyMapping {
                location: SessionKeyLocation::None,
                name: String::new(),
            }),
            false,
        )
        .unwrap();
        let (parts, ()) =
            http::Request::post("https://opencode.ai/inference/go/openai/v1/chat/completions")
                .body(())
                .unwrap()
                .into_parts();
        let parts = http.authorized(parts).await.unwrap();
        assert!(!parts.headers.contains_key("x-opencode-session"));
    }

    #[tokio::test]
    async fn custom_headers_and_session_key_header_are_injected() {
        let mut headers = BTreeMap::new();
        headers.insert("X-Custom".to_owned(), "abc".to_owned());
        headers.insert("User-Agent".to_owned(), "Koharu".to_owned());
        let http = Http::configured(
            &headers,
            Some(&SessionKeyMapping {
                location: SessionKeyLocation::Header,
                name: "X-Session-Id".to_owned(),
            }),
            false,
        )
        .unwrap();

        // Caller User-Agent is preserved.
        let (parts, ()) = http::Request::post("https://example.com/v1/chat/completions")
            .header(USER_AGENT, "caller/1.0")
            .body(())
            .unwrap()
            .into_parts();
        let parts = http.authorized(parts).await.unwrap();
        assert_eq!(parts.headers["x-custom"], "abc");
        assert_eq!(parts.headers[USER_AGENT], "caller/1.0");
        assert!(parts.headers.contains_key("x-session-id"));

        // Without caller User-Agent, endpoint User-Agent applies.
        let (parts, ()) = http::Request::post("https://example.com/v1/chat/completions")
            .body(())
            .unwrap()
            .into_parts();
        let parts = http.authorized(parts).await.unwrap();
        assert_eq!(parts.headers[USER_AGENT], "Koharu");
    }

    #[test]
    fn body_session_key_is_injected_only_when_absent() {
        let http = Http::configured(
            &BTreeMap::new(),
            Some(&SessionKeyMapping {
                location: SessionKeyLocation::Body,
                name: "session_id".to_owned(),
            }),
            false,
        )
        .unwrap();
        let injected =
            http.inject_session_body(Bytes::from_static(br#"{"model":"x"}"#), &Method::POST);
        let parsed: Value = serde_json::from_slice(&injected).unwrap();
        assert_eq!(parsed["model"], "x");
        assert_eq!(parsed["session_id"].as_str(), Some(session_id_str()));

        let preserved = http.inject_session_body(
            Bytes::from_static(br#"{"model":"x","session_id":"mine"}"#),
            &Method::POST,
        );
        let parsed: Value = serde_json::from_slice(&preserved).unwrap();
        assert_eq!(parsed, json!({"model": "x", "session_id": "mine"}));
    }

    #[test]
    fn header_and_session_validation_rejects_control_characters() {
        let mut bad = BTreeMap::new();
        bad.insert("X-Test".to_owned(), "ok\r\nX-Evil: 1".to_owned());
        assert!(Http::configured(&bad, None, false).is_err());

        assert!(
            Http::configured(
                &BTreeMap::new(),
                Some(&SessionKeyMapping {
                    location: SessionKeyLocation::Header,
                    name: "X-Bad\nHeader".to_owned(),
                }),
                false,
            )
            .is_err()
        );
        assert!(
            Http::configured(
                &BTreeMap::new(),
                Some(&SessionKeyMapping {
                    location: SessionKeyLocation::Body,
                    name: "bad\0key".to_owned(),
                }),
                false,
            )
            .is_err()
        );
    }
}

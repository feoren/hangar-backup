//! The agent's side of `/agent/v1`: one HTTP/1.1 client over TLS 1.3, a frame of retries around
//! every request, and one method per route.

use hangar_backup_protocol::Warning;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use hangar_backup_protocol::admin::ErrorBody;
use hangar_backup_protocol::agent::{
    ChunkQuery, CommandResult, CoverPage, DevicePause, DeviceToken, EnrollRequest, EnrollResponse,
    EntryPage, EntryPageResponse, FinishRun, MissingChunks, PollResponse, Progress,
    ProgressResponse, RestoreCount, StartRun, StartedRun, AGENT_FEATURES, MAX_PAGE_BYTES,
};
#[cfg(any(target_os = "linux", test))]
use hangar_backup_protocol::disk::{
    RescueImages, RescueResult, RescueSession, RescueSessionRequest, RESCUE_HALF_BYTES,
};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::proof::{
    FileProof, ProofAnswer, ProofRequest, ReadTicket, READ_TICKETS_HEADER,
};
use hangar_backup_protocol::{
    validate_address, ChunkId, Fingerprint, InviteError, Target, PROTOCOL_HEADER, PROTOCOL_VERSION,
    VERSION,
};
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use hyper::header::{HeaderValue, AUTHORIZATION, CONTENT_TYPE, DATE, RETRY_AFTER, USER_AGENT};
use hyper::{Method, Request, StatusCode};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use jiff::fmt::rfc2822;
use jiff::Timestamp;
use rustls::{ClientConfig, RootCertStore};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::control::{Control, Halt};
use crate::pace::Pace;
use crate::timing::Timing;

/// No answer of the server is larger; a bigger one is not the server's. A page of a file list comes
/// with a little around it.
const MAX_ANSWER_BYTES: usize = MAX_PAGE_BYTES + 1024;
const BASE: &str = "/agent/v1";
/// The routes of the boot stick.
const RESCUE_BASE: &str = "/api/v1/rescue";
const MAX_HEALTH_BYTES: usize = 1024;
const UNKNOWN: i64 = i64::MIN;
/// A program of a few MB, also over a slow line.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("the server address is not usable: {0}")]
    Address(#[from] InviteError),
    #[error("TLS cannot be set up: {0}")]
    Tls(String),
    #[error("the device token cannot be sent")]
    Token,
    #[error("the server cannot be reached: {0}")]
    Network(String),
    #[error("the server did not answer in time")]
    Timeout,
    #[error("the server's answer is not what the protocol says")]
    Answer,
    #[error("the server answered {status}{}", code.as_deref().map(|c| format!(" ({c})")).unwrap_or_default())]
    Status { status: u16, code: Option<String> },
    #[error("the device was removed on the server")]
    Removed,
    #[error("the server does not speak protocol {PROTOCOL_VERSION}; one side needs an update")]
    Protocol,
    #[error("the server's disk is full")]
    DiskFull,
    #[error("stopped")]
    Halted(Halt),
}

impl ApiError {
    /// No backup begins while the computer is paused.
    pub fn is_paused(&self) -> bool {
        matches!(self, Self::Status { status: 409, code: Some(code) } if code == "paused")
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// Whether the admin wanted the run to end that this one would go on with.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Status { status: 409, code } if code.as_deref() == Some("cancelled"))
    }

    /// Whether it is the line or the server's state that failed, not what was asked: once the server
    /// answers again, the same run may well succeed. Also when the server gave the run up meanwhile.
    pub fn is_break(&self) -> bool {
        match self {
            Self::Network(_) | Self::Timeout => true,
            Self::Status { status, code } => {
                matches!(status, 429 | 500..=599)
                    || (*status == 409 && code.as_deref() == Some("not_running"))
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
pub struct Api {
    inner: Arc<Inner>,
    /// Goes along with every request, see [`Api::with_tickets`].
    tickets: Option<HeaderValue>,
}

struct Inner {
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
    origin: String,
    token: Option<DeviceToken>,
    /// [`BASE`], or [`RESCUE_BASE`] for a boot stick.
    base: &'static str,
    timing: Timing,
    pace: Pace,
    /// Whether the server's config says it takes the code beside a message.
    reasons: AtomicBool,
    expected: AtomicBool,
    /// What the poll names; [`AGENT_FEATURES`] until told otherwise.
    features: OnceLock<String>,
    /// How far the clock of the server is ahead of this one, in ms; [`UNKNOWN`] before the first
    /// answer.
    ahead: AtomicI64,
}

struct Spec {
    method: Method,
    path: String,
    body: Bytes,
    content_type: &'static str,
}

struct Reply {
    status: StatusCode,
    retry_after: Option<Duration>,
    body: Bytes,
}

enum Verdict {
    Retry(ApiError),
    Fail(ApiError),
}

/// How often a request is tried.
#[derive(Clone, Copy)]
enum Tries {
    Once(Duration),
    Within(Duration),
}

impl Api {
    /// `fingerprint` pins the server's own certificate; without it the system's certificate
    /// authorities decide, as in a browser.
    pub fn new(
        address: &str,
        fingerprint: Option<Fingerprint>,
        token: Option<DeviceToken>,
        timing: Timing,
    ) -> Result<Self, ApiError> {
        let tls = match fingerprint {
            Some(fingerprint) => hangar_backup_tls::client_config(fingerprint)
                .map_err(|error| ApiError::Tls(error.to_string()))?,
            None => system_config()?,
        };
        Self::build(address, tls, token, BASE, timing)
    }

    /// The boot stick: `start` pins the certificate the rescue code names; without it the
    /// system's certificate authorities decide. `token` is that of the session.
    #[cfg(any(target_os = "linux", test))]
    pub fn rescue(
        address: &str,
        start: Option<[u8; RESCUE_HALF_BYTES]>,
        token: Option<DeviceToken>,
        timing: Timing,
    ) -> Result<Self, ApiError> {
        let tls = match start {
            Some(start) => hangar_backup_tls::client_config_starting(start)
                .map_err(|error| ApiError::Tls(error.to_string()))?,
            None => system_config()?,
        };
        Self::build(address, tls, token, RESCUE_BASE, timing)
    }

    fn build(
        address: &str,
        tls: ClientConfig,
        token: Option<DeviceToken>,
        base: &'static str,
        timing: Timing,
    ) -> Result<Self, ApiError> {
        validate_address(address)?;
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_nodelay(true);
        http.set_connect_timeout(Some(timing.connect_timeout));
        // `https://` addresses never fall back to plain HTTP: the scheme of the address decides,
        // and `validate_address` lets only this computer's own addresses use `http://`.
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls)
            .https_or_http()
            .enable_http1()
            .wrap_connector(http);
        let client = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .build(connector);
        Ok(Self {
            tickets: None,
            inner: Arc::new(Inner {
                client,
                origin: address.to_owned(),
                token,
                base,
                timing,
                pace: Pace::default(),
                reasons: AtomicBool::new(false),
                expected: AtomicBool::new(false),
                features: OnceLock::new(),
                ahead: AtomicI64::new(UNKNOWN),
            }),
        })
    }

    pub fn timing(&self) -> &Timing {
        &self.inner.timing
    }

    /// What this agent can do on this computer, for the polls from now on. Said once.
    pub fn announce(&self, features: String) {
        let _ = self.inner.features.set(features);
    }

    /// Whether the server answers and speaks this agent's protocol. No sign-in.
    pub async fn health(&self) -> Result<(), ApiError> {
        let body = self.public("/api/v1/health", MAX_HEALTH_BYTES).await?;
        let spoken = serde_json::from_slice::<serde_json::Value>(&body)
            .map_err(|_| ApiError::Answer)?["protocol_version"]
            .as_u64();
        match spoken == Some(u64::from(PROTOCOL_VERSION)) {
            true => Ok(()),
            false => Err(ApiError::Protocol),
        }
    }

    /// How fast backups may send; `None` for as fast as it goes.
    pub fn limit_upload(&self, kib_per_second: Option<u32>) {
        self.inner.pace.set(kib_per_second);
    }

    pub async fn enroll(&self, request: &EnrollRequest) -> Result<EnrollResponse, ApiError> {
        let tries = Tries::Once(self.timing().attempt_timeout);
        self.json("/enroll".into(), request, tries, &Control::idle())
            .await
    }

    /// The time by the server's clock, to a second, as its last answer told it.
    pub fn server_now_ms(&self) -> Option<i64> {
        let ahead = self.inner.ahead.load(Ordering::Relaxed);
        (ahead != UNKNOWN).then(|| Timestamp::now().as_millisecond().saturating_add(ahead))
    }

    /// One try: `seconds_ago` is only right now.
    pub async fn pause(&self, pause: &DevicePause, control: &Control) -> Result<(), ApiError> {
        let body = serde_json::to_vec(pause).map_err(|_| ApiError::Answer)?;
        let spec = Spec {
            method: Method::PUT,
            path: "/pause".into(),
            body: body.into(),
            content_type: "application/json",
        };
        let tries = Tries::Once(self.timing().attempt_timeout);
        self.exchange(&spec, tries, control).await.map(drop)
    }

    /// Whether the server takes what a run counted ahead.
    pub fn send_expected(&self, takes: bool) {
        self.inner.expected.store(takes, Ordering::Relaxed);
    }

    pub fn takes_expected(&self) -> bool {
        self.inner.expected.load(Ordering::Relaxed)
    }

    pub fn send_reasons(&self, takes: bool) {
        self.inner.reasons.store(takes, Ordering::Relaxed);
    }

    fn takes_reasons(&self) -> bool {
        self.inner.reasons.load(Ordering::Relaxed)
    }

    /// One try, held open by the server for up to 25 seconds. `working` names the commands that
    /// need not be handed out again.
    pub async fn poll(&self, revision: i64, working: &[i64]) -> Result<PollResponse, ApiError> {
        let working: Vec<String> = working.iter().map(i64::to_string).collect();
        let features = self.inner.features.get().map(String::as_str);
        let mut path = format!(
            "/poll?revision={revision}&agent_version={}&working={}&features={}",
            VERSION,
            working.join(","),
            features.unwrap_or(AGENT_FEATURES)
        );
        if let Some(target) = Target::this() {
            path = format!("{path}&target={target}");
        }
        let tries = Tries::Once(self.timing().poll_timeout);
        let reply = self
            .exchange(&empty(Method::GET, path), tries, &Control::idle())
            .await?;
        decode(&reply)
    }

    pub async fn command_result(
        &self,
        id: i64,
        result: &CommandResult,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/commands/{id}/result");
        let plain = (!self.takes_reasons()).then(|| {
            let mut plain = result.clone();
            match &mut plain {
                CommandResult::Failed {
                    reason, warnings, ..
                } => {
                    *reason = None;
                    strip(warnings);
                }
                CommandResult::Restored { warnings, .. } => strip(warnings),
                _ => {}
            }
            plain
        });
        self.post(
            path,
            plain.as_ref().unwrap_or(result),
            self.retry(),
            control,
        )
        .await
        .map(drop)
    }

    /// Takes the code of a boot stick. One try: the code is gone once the server took it.
    #[cfg(any(target_os = "linux", test))]
    pub async fn rescue_session(&self, code: String) -> Result<RescueSession, ApiError> {
        let request = RescueSessionRequest { code };
        let tries = Tries::Once(self.timing().attempt_timeout);
        self.json("/session".into(), &request, tries, &Control::idle())
            .await
    }

    /// Gives the session up.
    #[cfg(any(target_os = "linux", test))]
    pub async fn rescue_leave(&self) -> Result<(), ApiError> {
        let spec = empty(Method::DELETE, "/session".into());
        self.exchange(
            &spec,
            Tries::Once(self.timing().attempt_timeout),
            &Control::idle(),
        )
        .await
        .map(drop)
    }

    #[cfg(any(target_os = "linux", test))]
    pub async fn rescue_images(&self) -> Result<RescueImages, ApiError> {
        let spec = empty(Method::GET, "/images".into());
        decode(&self.exchange(&spec, self.retry(), &Control::idle()).await?)
    }

    #[cfg(any(target_os = "linux", test))]
    pub async fn rescue_result(
        &self,
        snapshot: i64,
        result: &RescueResult,
    ) -> Result<(), ApiError> {
        let path = format!("/images/{snapshot}/result");
        self.post(path, result, self.retry(), &Control::idle())
            .await
            .map(drop)
    }

    /// The same server, asked for the files of a trial that were shown to it.
    pub fn with_tickets(&self, tickets: &[ReadTicket]) -> Result<Self, ApiError> {
        let value = HeaderValue::from_str(&ReadTicket::join(tickets));
        let mut value = value.map_err(|_| ApiError::Answer)?;
        value.set_sensitive(true);
        Ok(Self {
            inner: self.inner.clone(),
            tickets: Some(value),
        })
    }

    /// The next part of the file list a restore needs, from this page on.
    pub async fn restore_entries(
        &self,
        command: i64,
        page: u32,
        control: &Control,
    ) -> Result<EntryPageResponse, ApiError> {
        let spec = empty(
            Method::GET,
            format!("/commands/{command}/entries?page={page}"),
        );
        decode(&self.exchange(&spec, self.retry(), control).await?)
    }

    /// One page of the block list of the image a restore writes back.
    pub async fn restore_image_page(
        &self,
        command: i64,
        page: u32,
        control: &Control,
    ) -> Result<ImagePage, ApiError> {
        let spec = empty(
            Method::GET,
            match self.inner.base == RESCUE_BASE {
                true => format!("/images/{command}/blocks?page={page}"),
                false => format!("/commands/{command}/image?page={page}"),
            },
        );
        decode(&self.exchange(&spec, self.retry(), control).await?)
    }

    /// What the server wants to be shown before a trial may read anything.
    pub async fn proof_request(
        &self,
        command: i64,
        control: &Control,
    ) -> Result<ProofRequest, ApiError> {
        let spec = empty(Method::GET, format!("/commands/{command}/proof"));
        decode(&self.exchange(&spec, self.retry(), control).await?)
    }

    pub async fn show(
        &self,
        command: i64,
        proof: &FileProof,
        control: &Control,
    ) -> Result<ProofAnswer, ApiError> {
        let path = format!("/commands/{command}/proof");
        self.json(path, proof, self.retry(), control).await
    }

    /// Tells the server how far a restore is. 409 when the order is answered or withdrawn.
    /// Some of what a check before deleting found. One try: the server waits no longer than the
    /// check lasts.
    pub async fn listing(
        &self,
        command: i64,
        page: &CoverPage,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/commands/{command}/listing");
        self.post(
            path,
            page,
            Tries::Once(self.timing().measure_limit),
            control,
        )
        .await
        .map(drop)
    }

    pub async fn restore_progress(
        &self,
        command: i64,
        count: &RestoreCount,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/commands/{command}/progress");
        self.post(
            path,
            count,
            Tries::Once(self.timing().attempt_timeout),
            control,
        )
        .await
        .map(drop)
    }

    /// A chunk of a file on this page of the list.
    pub async fn restore_chunk(
        &self,
        command: i64,
        page: u32,
        id: ChunkId,
        control: &Control,
    ) -> Result<Bytes, ApiError> {
        let spec = empty(
            Method::GET,
            match self.inner.base == RESCUE_BASE {
                true => format!("/images/{command}/chunks/{id}?page={page}"),
                false => format!("/commands/{command}/chunks/{id}?page={page}"),
            },
        );
        Ok(self.exchange(&spec, self.retry(), control).await?.body)
    }

    /// The files on a page of an earlier run's list that this run may take over.
    pub async fn earlier_files(
        &self,
        run: i64,
        earlier: i64,
        page: u32,
        control: &Control,
    ) -> Result<EntryPageResponse, ApiError> {
        let path = format!("/runs/{run}/earlier/{earlier}?page={page}");
        let spec = empty(Method::GET, path);
        decode(&self.exchange(&spec, self.retry(), control).await?)
    }

    pub async fn start_run(
        &self,
        request: &StartRun,
        control: &Control,
    ) -> Result<StartedRun, ApiError> {
        self.json("/runs".into(), request, self.retry(), control)
            .await
    }

    pub async fn missing(
        &self,
        run_id: i64,
        ids: Vec<ChunkId>,
        control: &Control,
    ) -> Result<MissingChunks, ApiError> {
        let query = ChunkQuery { run_id, ids };
        self.json("/chunks/missing".into(), &query, self.retry(), control)
            .await
    }

    pub async fn put_chunk(
        &self,
        run_id: i64,
        id: ChunkId,
        data: Bytes,
        control: &Control,
    ) -> Result<(), ApiError> {
        let spec = Spec {
            method: Method::PUT,
            path: format!("/chunks/{id}?run_id={run_id}"),
            body: data,
            content_type: "application/octet-stream",
        };
        let paced = self.inner.pace.wait(spec.body.len(), control).await;
        paced.map_err(ApiError::Halted)?;
        self.exchange(&spec, self.retry(), control).await.map(drop)
    }

    pub async fn put_page(
        &self,
        run_id: i64,
        page: &EntryPage,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/runs/{run_id}/entries");
        self.post(path, page, self.retry(), control).await.map(drop)
    }

    /// A page of the block list of an image, once every chunk it names is on the server.
    pub async fn put_image_page(
        &self,
        run_id: i64,
        page: &ImagePage,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/runs/{run_id}/blocks");
        self.post(path, page, self.retry(), control).await.map(drop)
    }

    pub async fn progress(
        &self,
        run_id: i64,
        progress: &Progress,
        control: &Control,
    ) -> Result<ProgressResponse, ApiError> {
        let path = format!("/runs/{run_id}/progress");
        self.json(path, progress, self.retry(), control).await
    }

    /// With `limit`, the one a run that already failed or stopped is given.
    pub async fn finish(
        &self,
        run_id: i64,
        finish: &FinishRun,
        limit: Option<Duration>,
        control: &Control,
    ) -> Result<(), ApiError> {
        let path = format!("/runs/{run_id}/finish");
        let plain = (!self.takes_reasons()).then(|| {
            let mut plain = finish.clone();
            plain.reason = None;
            strip(&mut plain.warnings);
            plain
        });
        let finish = plain.as_ref().unwrap_or(finish);
        let tries = limit.map_or_else(|| self.retry(), Tries::Within);
        self.post(path, finish, tries, control).await.map(drop)
    }

    /// A program the server hands out (`GET /downloads/<file>`, public, one try). More than
    /// `limit` bytes is not the program.
    pub async fn download(&self, file: &str, limit: usize) -> Result<Bytes, ApiError> {
        self.public(&format!("/downloads/{file}"), limit).await
    }

    async fn public(&self, path: &str, limit: usize) -> Result<Bytes, ApiError> {
        let inner = &self.inner;
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("{}{path}", inner.origin))
            .header(USER_AGENT, format!("hangar-backup-agent/{VERSION}"))
            .body(Full::new(Bytes::new()))
            .map_err(|_| ApiError::Answer)?;
        let exchange = async {
            let response = inner
                .client
                .request(request)
                .await
                .map_err(|error| ApiError::Network(describe(&error)))?;
            let status = response.status();
            if !status.is_success() {
                let reply = Reply {
                    status,
                    retry_after: None,
                    body: Bytes::new(),
                };
                return Err(match verdict(&reply) {
                    Verdict::Fail(error) | Verdict::Retry(error) => error,
                });
            }
            let body = Limited::new(response.into_body(), limit)
                .collect()
                .await
                .map_err(|error| match error.is::<LengthLimitError>() {
                    true => ApiError::Answer,
                    false => ApiError::Network("the download broke off".into()),
                })?;
            Ok(body.to_bytes())
        };
        tokio::time::timeout(DOWNLOAD_TIMEOUT, exchange)
            .await
            .map_err(|_| ApiError::Timeout)?
    }

    fn retry(&self) -> Tries {
        Tries::Within(self.timing().request_limit)
    }

    /// The answer of a route that says nothing but that it worked is empty.
    async fn post<B: Serialize>(
        &self,
        path: String,
        body: &B,
        tries: Tries,
        control: &Control,
    ) -> Result<Reply, ApiError> {
        let body = serde_json::to_vec(body).map_err(|_| ApiError::Answer)?;
        let spec = Spec {
            method: Method::POST,
            path,
            body: body.into(),
            content_type: "application/json",
        };
        self.exchange(&spec, tries, control).await
    }

    async fn json<B: Serialize, R: DeserializeOwned>(
        &self,
        path: String,
        body: &B,
        tries: Tries,
        control: &Control,
    ) -> Result<R, ApiError> {
        decode(&self.post(path, body, tries, control).await?)
    }

    /// Sends the request, again after a network error, a timeout, 408, 5xx or 429, until `tries` runs
    /// out. Every route accepts the same request twice.
    async fn exchange(
        &self,
        spec: &Spec,
        tries: Tries,
        control: &Control,
    ) -> Result<Reply, ApiError> {
        let timing = self.timing();
        let started = Instant::now();
        let mut wait = timing.retry_first;
        loop {
            let attempt_timeout = match tries {
                Tries::Once(timeout) => timeout,
                // Also the one try ends with the time all of them have.
                Tries::Within(limit) => timing
                    .attempt_timeout
                    .min(limit.saturating_sub(started.elapsed())),
            };
            let outcome = tokio::select! {
                outcome = self.attempt(spec, attempt_timeout) => outcome,
                reason = control.wait() => return Err(ApiError::Halted(reason)),
            };
            let (error, after) = match outcome {
                Ok(reply) if reply.status.is_success() => return Ok(reply),
                Ok(reply) => match verdict(&reply) {
                    Verdict::Fail(error) => return Err(error),
                    Verdict::Retry(error) => (
                        error,
                        reply
                            .retry_after
                            .map(|after| after.min(timing.retry_after_max)),
                    ),
                },
                Err(error @ (ApiError::Network(_) | ApiError::Timeout)) => (error, None),
                Err(error) => return Err(error),
            };
            let Tries::Within(limit) = tries else {
                return Err(error);
            };
            let pause = after.map_or(wait, |after| after.max(wait));
            if started.elapsed() + pause > limit {
                return Err(error);
            }
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                reason = control.wait() => return Err(ApiError::Halted(reason)),
            }
            wait = (wait * 2).min(timing.retry_max);
        }
    }

    async fn attempt(&self, spec: &Spec, timeout: Duration) -> Result<Reply, ApiError> {
        let inner = &self.inner;
        let mut request = Request::builder()
            .method(spec.method.clone())
            .uri(format!("{}{}{}", inner.origin, inner.base, spec.path))
            .header(PROTOCOL_HEADER, PROTOCOL_VERSION)
            .header(USER_AGENT, format!("hangar-backup-agent/{VERSION}"))
            .header(CONTENT_TYPE, spec.content_type)
            .body(Full::new(spec.body.clone()))
            .map_err(|_| ApiError::Answer)?;
        if let Some(token) = &inner.token {
            let mut value = HeaderValue::from_str(&format!("Bearer {}", token.0))
                .map_err(|_| ApiError::Token)?;
            value.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        if let Some(tickets) = &self.tickets {
            let headers = request.headers_mut();
            headers.insert(READ_TICKETS_HEADER, tickets.clone());
        }
        let exchange = async {
            let response = inner
                .client
                .request(request)
                .await
                .map_err(|error| ApiError::Network(describe(&error)))?;
            let status = response.status();
            let date = response
                .headers()
                .get(DATE)
                .and_then(|value| value.to_str().ok())
                .and_then(|text| rfc2822::DateTimeParser::new().parse_timestamp(text).ok());
            if let Some(date) = date {
                let ahead = date.as_millisecond() - Timestamp::now().as_millisecond();
                inner.ahead.store(ahead, Ordering::Relaxed);
            }
            let retry_after = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|text| text.trim().parse::<u64>().ok())
                .map(Duration::from_secs);
            let body = Limited::new(response.into_body(), MAX_ANSWER_BYTES)
                .collect()
                .await
                .map_err(|error| match error.is::<LengthLimitError>() {
                    true => ApiError::Answer,
                    false => ApiError::Network("the answer broke off".into()),
                })?
                .to_bytes();
            Ok(Reply {
                status,
                retry_after,
                body,
            })
        };
        tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| ApiError::Timeout)?
    }
}

/// Leaves out what a server without reasons does not know.
fn strip(warnings: &mut [Warning]) {
    for warning in warnings {
        warning.reason = None;
    }
}

/// An error with the causes behind it.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn empty(method: Method, path: String) -> Spec {
    Spec {
        method,
        path,
        body: Bytes::new(),
        content_type: "application/json",
    }
}

fn decode<R: DeserializeOwned>(reply: &Reply) -> Result<R, ApiError> {
    serde_json::from_slice(&reply.body).map_err(|_| ApiError::Answer)
}

fn verdict(reply: &Reply) -> Verdict {
    let status = reply.status;
    match status.as_u16() {
        // Only the server's own word that the token is unknown counts: a proxy or a captive
        // portal in between also answers 401.
        401 if error_code(&reply.body).as_deref() == Some("token") => {
            Verdict::Fail(ApiError::Removed)
        }
        426 => Verdict::Fail(ApiError::Protocol),
        507 => Verdict::Fail(ApiError::DiskFull),
        // The server gave up on a client below its minimum rate; a later try may be faster.
        408 | 429 | 500..=599 => Verdict::Retry(status_error(reply)),
        _ => Verdict::Fail(status_error(reply)),
    }
}

fn status_error(reply: &Reply) -> ApiError {
    ApiError::Status {
        status: reply.status.as_u16(),
        code: error_code(&reply.body),
    }
}

/// The server's stable error code, if the answer has one in the form the protocol promises:
/// lowercase letters and underscores, up to 40. Anything else is not the server's.
fn error_code(body: &[u8]) -> Option<String> {
    let code = serde_json::from_slice::<ErrorBody>(body).ok()?.code;
    let fits = !code.is_empty()
        && code.len() <= 40
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_');
    fits.then_some(code)
}

fn system_config() -> Result<ClientConfig, ApiError> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    if roots.is_empty() {
        return Err(ApiError::Tls(
            "the system has no certificate authorities".into(),
        ));
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| ApiError::Tls(error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, body: &str) -> Reply {
        Reply {
            status: StatusCode::from_u16(status).unwrap(),
            retry_after: None,
            body: Bytes::from(body.to_owned()),
        }
    }

    /// A server that takes the request and never answers: one try alone must not outlast the time
    /// all of them have together.
    #[tokio::test]
    async fn a_try_is_no_longer_than_the_time_that_is_left() {
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", silent.local_addr().unwrap());
        let timing = Timing {
            attempt_timeout: Duration::from_secs(60),
            ..Timing::default()
        };
        let api = Api::new(&address, None, None, timing).unwrap();
        let begun = Instant::now();
        use hangar_backup_protocol::RunState;
        let finish = FinishRun {
            state: RunState::Failed,
            pages: 0,
            stats: Default::default(),
            warnings: Vec::new(),
            message: None,
            reason: None,
        };
        let limit = Some(Duration::from_millis(300));
        let sent = api.finish(1, &finish, limit, &Control::idle()).await;
        assert!(matches!(sent, Err(ApiError::Timeout)), "{sent:?}");
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "{:?}",
            begun.elapsed()
        );
    }

    #[test]
    fn only_the_servers_token_error_means_removed() {
        let token = reply(401, r#"{"code":"token","message":"x"}"#);
        assert!(matches!(verdict(&token), Verdict::Fail(ApiError::Removed)));
        for body in [
            "",
            "<html>login</html>",
            r#"{"code":"other","message":"x"}"#,
            r#"{"code":"TOKEN","message":"x"}"#,
        ] {
            let other = reply(401, body);
            assert!(
                matches!(
                    verdict(&other),
                    Verdict::Fail(ApiError::Status { status: 401, .. })
                ),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn an_answer_that_breaks_off_is_asked_for_again() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let body = r#"{"page":0,"entries":[],"next_page":null}"#;
            for sent in [&body[..9], body] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                assert!(stream.read(&mut request).await.unwrap() > 0);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(sent.as_bytes()).await.unwrap();
            }
        });
        let timing = Timing {
            retry_first: Duration::from_millis(5),
            ..Timing::default()
        };
        let api = Api::new(&address, None, None, timing).unwrap();
        let page = api.earlier_files(1, 2, 0, &Control::idle()).await.unwrap();
        assert!(page.entries.is_empty());
        server.await.unwrap();
    }

    /// Answers each request on its own connection with the next of `answers` and counts them.
    async fn serve(answers: Vec<String>) -> (String, tokio::task::JoinHandle<usize>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut served = 0;
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                assert!(stream.read(&mut request).await.unwrap() > 0);
                stream.write_all(answer.as_bytes()).await.unwrap();
                served += 1;
            }
            served
        });
        (address, server)
    }

    fn answer(status: &str, body: &str) -> String {
        let length = body.len();
        format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
    }

    fn quick() -> Timing {
        Timing {
            retry_first: Duration::from_millis(5),
            ..Timing::default()
        }
    }

    #[tokio::test]
    async fn a_client_that_was_too_slow_is_asked_again_with_a_pause() {
        let slow = answer(
            "408 Request Timeout",
            r#"{"code":"too_slow","message":"x"}"#,
        );
        let page = answer("200 OK", r#"{"page":0,"entries":[],"next_page":null}"#);
        let (address, server) = serve(vec![slow.clone(), slow, page]).await;
        let api = Api::new(&address, None, None, quick()).unwrap();
        let page = api.earlier_files(1, 2, 0, &Control::idle()).await.unwrap();
        assert!(page.entries.is_empty());
        assert_eq!(server.await.unwrap(), 3);
    }

    #[tokio::test]
    async fn a_full_disk_of_the_server_is_an_error_at_once() {
        let full = answer(
            "507 Insufficient Storage",
            r#"{"code":"disk_full","message":"x"}"#,
        );
        // A second answer waits in case the agent asks again, which it must not.
        let (address, server) = serve(vec![full.clone(), full]).await;
        let api = Api::new(&address, None, None, quick()).unwrap();
        let error = api.earlier_files(1, 2, 0, &Control::idle()).await;
        assert!(matches!(error, Err(ApiError::DiskFull)));
        assert!(!server.is_finished(), "asked again");
        server.abort();
    }

    #[test]
    fn a_code_is_taken_only_in_its_promised_form() {
        let code =
            |text: &str| error_code(format!(r#"{{"code":"{text}","message":""}}"#).as_bytes());
        assert_eq!(code("run_not_found").as_deref(), Some("run_not_found"));
        assert_eq!(code("Bad Code"), None);
        assert_eq!(code("a1"), None);
        assert_eq!(code(""), None);
        assert_eq!(code(&"a".repeat(41)), None);
        assert_eq!(code(&"a".repeat(40)).map(|c| c.len()), Some(40));
    }

    #[test]
    fn only_the_admins_cancel_counts_as_one() {
        let refused = |status, code: &str| ApiError::Status {
            status,
            code: Some(code.into()),
        };
        assert!(refused(409, "cancelled").is_cancelled());
        assert!(!refused(409, "page_conflict").is_cancelled());
        assert!(!refused(500, "cancelled").is_cancelled());
        assert!(!ApiError::Timeout.is_cancelled());
    }
}

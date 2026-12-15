use std::{
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{multipart, Client, RequestBuilder, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    project::{PendingJob, Store, MAX_RESULT_BYTES},
    Result,
};

pub fn base_url(value: &str) -> Result<String> {
    let url = Url::parse(value.trim()).map_err(|_| "Nhập địa chỉ API hợp lệ.")?;
    if url.host().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)))
    {
        return Err(
            "Dùng địa chỉ HTTPS cho gateway. Kết nối nội bộ localhost có thể dùng HTTP.".into(),
        );
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Dán Base URL và nhập khóa API vào ô riêng.".into());
    }
    let address = url.as_str().trim_end_matches('/');
    if is_gateway(address) {
        return Ok(address.to_owned());
    }
    if let Some((prefix, endpoint)) = address.rsplit_once("/api/v1/") {
        if matches!(
            endpoint,
            "audio/speech" | "audio/health" | "audio/generations" | "chat/completions"
        ) {
            return Ok(format!("{prefix}/api/v1"));
        }
        if endpoint == "audio/jobs" || endpoint.starts_with("audio/jobs/") {
            return Err("Dán địa chỉ cơ sở của gateway kết thúc bằng /api/v1.".into());
        }
    }
    Ok(address.to_owned())
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn is_gateway(base_url: &str) -> bool {
    base_url.ends_with("/api/v1")
}

#[derive(Clone)]
pub struct Api {
    base_url: String,
    gateway: bool,
    token: String,
    client: Client,
    retry: Arc<Mutex<Option<RetryAfter>>>,
}

struct RetryAfter {
    until: Instant,
    message: String,
}

#[derive(Debug)]
struct Failure {
    message: String,
    permanent: bool,
}

impl Failure {
    fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            permanent: false,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

#[derive(Deserialize)]
struct Health {
    status: String,
    project_id: Option<String>,
    #[serde(default)]
    clone_options: bool,
    #[serde(default)]
    speech_tags: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechCapabilities {
    clone_options: bool,
    speech_tags: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Deserialize)]
struct JobResponse {
    job_id: String,
    status: Status,
    error: Option<ErrorResponse>,
}

#[derive(Deserialize)]
struct ErrorResponse {
    message: Option<String>,
    code: Option<String>,
    request_id: Option<String>,
    #[serde(default)]
    retryable: bool,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ErrorResponse,
}

impl ErrorResponse {
    fn description(&self) -> String {
        error_description(
            self.message().unwrap_or("Yêu cầu tạo giọng thất bại."),
            self.code.as_deref(),
            self.request_id.as_deref(),
        )
    }

    fn message(&self) -> Option<&str> {
        self.message
            .as_deref()
            .filter(|message| !message.trim().is_empty())
    }
}

fn error_description(message: &str, code: Option<&str>, request_id: Option<&str>) -> String {
    let details: Vec<_> = [
        code.map(|code| format!("mã {code}")),
        request_id.map(|id| format!("request ID {id}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if details.is_empty() {
        message.to_owned()
    } else {
        format!("{message} ({})", details.join(" · "))
    }
}

fn retry_delay(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        (date.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

impl Api {
    pub fn new(base: &str, token: String) -> Result<Self> {
        let base_url = base_url(base)?;
        let mut client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30));
        if base_url.starts_with("http://") {
            client = client
                .no_proxy()
                .resolve("localhost", ([127, 0, 0, 1], 0).into());
        }
        Ok(Self {
            gateway: is_gateway(&base_url),
            base_url,
            token,
            client: client.build()?,
            retry: Arc::new(Mutex::new(None)),
        })
    }

    pub fn uses_credentials(&self, endpoint: &str, token: &str) -> bool {
        self.base_url == endpoint && self.token == token
    }

    pub async fn check_connection(&self) -> Result<Option<String>> {
        self.health_project().await
    }

    fn waiting(&self) -> Option<Failure> {
        let guard = self.retry.lock().ok()?;
        let pending = guard.as_ref()?;
        let delay = pending.until.checked_duration_since(Instant::now())?;
        let seconds = delay
            .as_secs()
            .saturating_add(u64::from(delay.subsec_nanos() > 0));
        Some(Failure::retry(format!(
            "{} Thử lại sau {seconds} giây.",
            pending.message
        )))
    }

    async fn health_project(&self) -> Result<Option<String>> {
        Ok(self.health().await?.project_id)
    }

    pub async fn speech_capabilities(&self) -> Result<SpeechCapabilities> {
        let health = self.health().await?;
        Ok(SpeechCapabilities {
            clone_options: health.clone_options,
            speech_tags: health.speech_tags,
        })
    }

    async fn health(&self) -> Result<Health> {
        let path = if self.gateway {
            "/audio/health"
        } else {
            "/health"
        };
        let response = self
            .send(self.client.get(self.url(path)), StatusCode::OK)
            .await?;
        let health: Health = response
            .json()
            .await
            .map_err(|_| "The voice API returned an invalid health response.")?;
        if health.status != "ok" {
            return Err("The voice API reported that it is unavailable.".into());
        }
        if self.gateway
            && health
                .project_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
        {
            return Err("API không trả về dự án được cấp khóa.".into());
        }
        Ok(health)
    }

    pub async fn refresh(&self, store: &Store) -> Result<()> {
        let mut project = None;
        for job in store.pending_jobs()? {
            if store.recover_result(&job.id)? {
                continue;
            }
            if job.endpoint != self.base_url {
                store.update_job(
                    &job.id,
                    &job.status,
                    None,
                    Some("Reconnect to the voice API used for this generation."),
                )?;
                continue;
            }
            if self.gateway {
                let Some(expected) = job.gateway_project_id.as_deref() else {
                    store.update_job(
                        &job.id,
                        &job.status,
                        None,
                        Some("Yêu cầu này chưa có thông tin dự án API."),
                    )?;
                    continue;
                };
                let current = match &project {
                    Some(current) => current,
                    None => project.insert(self.health_project().await),
                };
                let notice = match current {
                    Ok(current) if current.as_deref() == Some(expected) => None,
                    Ok(_) => {
                        Some("Dùng khóa API của dự án đã gửi yêu cầu này để tiếp tục.".to_owned())
                    }
                    Err(error) => Some(error.to_string()),
                };
                if let Some(notice) = notice {
                    store.update_job(&job.id, &job.status, None, Some(&notice))?;
                    continue;
                }
            }
            self.refresh_job(store, &job).await?;
        }
        Ok(())
    }

    pub async fn submit(&self, store: &Store) -> Result<()> {
        let project = if self.gateway {
            self.health_project().await?
        } else {
            None
        };
        let id = store.enqueue(&self.base_url, project.as_deref())?;
        if let Some(job) = store.pending_jobs()?.into_iter().find(|job| job.id == id) {
            self.refresh_job(store, &job).await?;
        }
        Ok(())
    }

    pub async fn enqueue_blocks(
        &self,
        store: &Store,
        block_ids: &[String],
        revision: u64,
        clone_settings: Option<serde_json::Value>,
    ) -> Result<()> {
        let health = self.health().await?;
        if clone_settings.is_some() && !health.clone_options {
            return Err(
                "API chưa hỗ trợ các tùy chọn Voice Clone. Hãy dùng cấu hình mặc định.".into(),
            );
        }
        let project = if self.gateway {
            health.project_id.as_deref()
        } else {
            None
        };
        store.enqueue_blocks(
            &self.base_url,
            project,
            block_ids,
            revision,
            clone_settings.as_ref(),
            health.speech_tags,
        )?;
        Ok(())
    }

    pub async fn retry(&self, store: &Store, id: &str) -> Result<()> {
        let project = if self.gateway {
            self.health_project().await?
        } else {
            None
        };
        store.retry_job(id, &self.base_url, project.as_deref())
    }

    async fn refresh_job(&self, store: &Store, job: &PendingJob) -> Result<()> {
        if !store.job_is_active(&job.id)? {
            return Ok(());
        }
        if let Some(error) = self.waiting() {
            return store.update_job(&job.id, &job.status, None, Some(&error.message));
        }
        let report = match &job.remote_id {
            Some(remote_id) => self.job_status(remote_id).await,
            None => match store.reference_bytes(job) {
                Ok(reference) => self.send_job(job, reference).await,
                Err(_) => Err(Failure::retry("The saved reference WAV is unavailable.")),
            },
        };
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                let status = if error.permanent {
                    "failed"
                } else {
                    &job.status
                };
                return store.update_job(&job.id, status, None, Some(&error.message));
            }
        };
        let remote_id = report.job_id;
        let error = report.error.as_ref().map(ErrorResponse::description);
        let status = match report.status {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
            Status::Succeeded => {
                store.update_job(&job.id, "running", Some(&remote_id), None)?;
                if !store.job_is_active(&job.id)? {
                    return Ok(());
                }
                return match self.job_result(&remote_id).await {
                    Ok(audio) => match store.save_result(&job.id, &audio) {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            store.update_job(&job.id, "running", None, Some(&error.to_string()))
                        }
                    },
                    Err(error) => {
                        let status = if error.permanent { "failed" } else { "running" };
                        store.update_job(&job.id, status, None, Some(&error.message))
                    }
                };
            }
        };
        store.update_job(&job.id, status, Some(&remote_id), error.as_deref())
    }

    async fn send_job(
        &self,
        job: &PendingJob,
        audio: Vec<u8>,
    ) -> std::result::Result<JobResponse, Failure> {
        let request = if self.gateway {
            let mut payload = json!({
                "model": "omnivoice",
                "voice": "clone",
                "input": job.text,
                "reference_text": job.transcript,
                "reference_audio": STANDARD.encode(audio),
                "response_format": "wav"
            });
            if let Some(options) = &job.clone_settings {
                payload["generation_settings"] = options.clone();
            }
            self.client
                .post(self.url("/audio/generations"))
                .header("Idempotency-Key", &job.id)
                .json(&payload)
        } else {
            let audio = multipart::Part::bytes(audio)
                .file_name("reference.wav")
                .mime_str("audio/wav")
                .map_err(|_| Failure::retry("Can’t attach the reference WAV."))?;
            let mut fields = multipart::Form::new()
                .text("client_request_id", job.id.clone())
                .text("text", job.text.clone())
                .text("ref_text", job.transcript.clone())
                .part("voice_reference", audio);
            if let Some(options) = &job.clone_settings {
                fields = fields.text("generation_settings", options.to_string());
            }
            self.client
                .post(self.url("/v1/generations"))
                .multipart(fields)
        };
        let response = self.send(request, StatusCode::ACCEPTED).await?;
        self.parse_job(
            response,
            "The voice API returned an invalid generation response.",
        )
        .await
    }

    async fn job_status(&self, remote_id: &str) -> std::result::Result<JobResponse, Failure> {
        let id = self.validate_job_id(remote_id).ok_or_else(|| Failure {
            message: "The saved remote job ID is invalid.".to_owned(),
            permanent: true,
        })?;
        let response = self
            .send(self.client.get(self.job_url(&id)), StatusCode::OK)
            .await?;
        let report = self
            .parse_job(response, "The voice API returned an invalid job status.")
            .await?;
        if id != report.job_id {
            return Err(Failure::retry(
                "The voice API returned the status of a different job.",
            ));
        }
        Ok(report)
    }

    async fn job_result(&self, remote_id: &str) -> std::result::Result<Vec<u8>, Failure> {
        let mut response = self
            .send(
                self.client
                    .get(format!("{}/result", self.job_url(remote_id))),
                StatusCode::OK,
            )
            .await?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.split(';').next());
        if !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("audio/wav")) {
            return Err(Failure::retry(
                "The voice API returned an unexpected audio format.",
            ));
        }

        let mut audio = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| Failure::retry("The generated WAV download was interrupted."))?
        {
            if audio.len() + chunk.len() > MAX_RESULT_BYTES {
                return Err(Failure {
                    message: "The generated WAV exceeds 64 MiB.".to_owned(),
                    permanent: true,
                });
            }
            audio.extend_from_slice(&chunk);
        }
        Ok(audio)
    }

    async fn parse_job(
        &self,
        response: Response,
        error: &'static str,
    ) -> std::result::Result<JobResponse, Failure> {
        let mut job: JobResponse = response.json().await.map_err(|_| Failure::retry(error))?;
        job.job_id = self
            .validate_job_id(&job.job_id)
            .ok_or_else(|| Failure::retry(error))?;
        Ok(job)
    }

    fn validate_job_id(&self, id: &str) -> Option<String> {
        if !self.gateway {
            return Uuid::parse_str(id).ok().map(|id| id.to_string());
        }
        if id.len() != 64
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return None;
        }
        Some(id.to_owned())
    }

    async fn send(
        &self,
        request: RequestBuilder,
        expected: StatusCode,
    ) -> std::result::Result<Response, Failure> {
        if let Some(error) = self.waiting() {
            return Err(error);
        }
        let mut response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    Failure::retry("The voice API request timed out. It will be checked again.")
                } else {
                    Failure::retry("Can’t reach the voice API. Check the URL and connection.")
                }
            })?;
        let status = response.status();
        if status == expected {
            return Ok(response);
        }

        let retry_after = if self.gateway
            && matches!(
                status,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
            ) {
            response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| retry_delay(value.to_str().ok()?))
                .or_else(|| {
                    (status == StatusCode::TOO_MANY_REQUESTS).then(|| Duration::from_secs(5))
                })
                .and_then(|delay| Instant::now().checked_add(delay))
        } else {
            None
        };
        let request_id = response
            .headers()
            .get("X-Request-ID")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut envelope = None;
        if self.gateway && (status.is_client_error() || status.is_server_error()) {
            let mut body = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len() + chunk.len() > 16 * 1024 {
                    body.clear();
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            envelope = serde_json::from_slice::<ErrorEnvelope>(&body)
                .ok()
                .map(|body| body.error);
        }
        let fallback = match status {
            StatusCode::UNAUTHORIZED => {
                "Khóa API không hợp lệ, đã hết hạn hoặc đã bị thu hồi.".to_owned()
            }
            StatusCode::FORBIDDEN => {
                "Kiểm tra quyền audio:speech trên cả dự án API và khóa.".to_owned()
            }
            StatusCode::GONE => "Kết quả OmniVoice đã hết hạn. Hãy tạo lại đoạn thoại.".to_owned(),
            StatusCode::TOO_MANY_REQUESTS => "Gateway OmniVoice đang giới hạn yêu cầu.".to_owned(),
            StatusCode::NOT_FOUND => {
                "The API endpoint or job was unavailable. A previous result may have expired."
                    .to_owned()
            }
            status if status.is_redirection() => {
                "The voice API redirected the request. Enter its direct URL.".to_owned()
            }
            _ => format!("The voice API returned HTTP {}.", status.as_u16()),
        };
        let upstream = envelope.as_ref();
        let auth_error = matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
        let message = error_description(
            if auth_error {
                &fallback
            } else {
                upstream
                    .and_then(ErrorResponse::message)
                    .unwrap_or(&fallback)
            },
            upstream.and_then(|error| error.code.as_deref()),
            request_id
                .as_deref()
                .or_else(|| upstream.and_then(|error| error.request_id.as_deref())),
        );
        let permanent = matches!(status.as_u16(), 400 | 404 | 409 | 410 | 413 | 415 | 422)
            && !(status == StatusCode::CONFLICT && upstream.is_some_and(|error| error.retryable));
        if let Some(until) = retry_after {
            if let Ok(mut pending) = self.retry.lock() {
                if pending
                    .as_ref()
                    .is_none_or(|current| current.until <= until)
                {
                    *pending = Some(RetryAfter {
                        until,
                        message: message.clone(),
                    });
                }
            }
            if let Some(error) = self.waiting() {
                return Err(error);
            }
        }
        Err(Failure { message, permanent })
    }

    fn job_url(&self, id: &str) -> String {
        let route = if self.gateway {
            "/audio/jobs"
        } else {
            "/v1/jobs"
        };
        self.url(&format!("{route}/{id}"))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }
}

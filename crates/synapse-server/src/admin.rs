//! Authenticated self-update (web-deploy): `POST /admin/update` runs the update script
//! asynchronously (one at a time), `GET /admin/update` reports its status.
//!
//! Exit code 0 = updated: the server then exits gracefully so systemd (`Restart=always`)
//! starts the new binary. Exit code 10 = already up to date, no restart. Anything else = failed.

use crate::AppState;
use crate::auth::bearer;
use crate::error::ApiError;
use axum::Json;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use synapse_sync::protocol::{UpdateState, UpdateStatus};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub const EXIT_UP_TO_DATE: i32 = 10;
const COOLDOWN: Duration = Duration::from_secs(60);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const RATE_MAX: usize = 20;
const LOG_FILE: &str = "update.log";
const LOG_TAIL: u64 = 4096;

pub struct Updater {
    status: Mutex<UpdateStatus>,
    last_trigger: Mutex<Option<Instant>>,
    hits: Mutex<VecDeque<Instant>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            status: Mutex::new(UpdateStatus {
                state: UpdateState::Idle,
                started_at_ms: None,
                finished_at_ms: None,
                exit_code: None,
                log_tail: String::new(),
            }),
            last_trigger: Mutex::new(None),
            hits: Mutex::new(VecDeque::new()),
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Updater {
    /// Sliding-window limit on all admin requests (also throttles token guessing).
    fn rate_ok(&self) -> bool {
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while hits
            .front()
            .is_some_and(|t| now.duration_since(*t) > RATE_WINDOW)
        {
            hits.pop_front();
        }
        if hits.len() >= RATE_MAX {
            return false;
        }
        hits.push_back(now);
        true
    }
}

pub async fn admin_guard(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let Some(expected) = state.update_token.as_ref() else {
        return Err(ApiError::not_found("update endpoint is disabled"));
    };
    if !state.updater.rate_ok() {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate limited"));
    }
    let given = blake3::hash(bearer(&req).unwrap_or("").as_bytes());
    if given != *expected {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid update token",
        ));
    }
    Ok(next.run(req).await)
}

pub async fn status(State(state): State<AppState>) -> Json<UpdateStatus> {
    let snapshot = || {
        state
            .updater
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    };
    let mut st = snapshot();
    if st.state == UpdateState::Running {
        let tail = log_tail(&state.data_dir.join(LOG_FILE)).await;
        // It may have finished while reading.
        st = snapshot();
        if st.state == UpdateState::Running {
            st.log_tail = tail;
        }
    }
    Json(st)
}

/// The last bytes of the script output; empty if there is none.
async fn log_tail(log: &Path) -> String {
    let read = async {
        let mut file = tokio::fs::File::open(log).await?;
        let len = file.metadata().await?.len();
        file.seek(std::io::SeekFrom::Start(len.saturating_sub(LOG_TAIL)))
            .await?;
        let mut bytes = Vec::new();
        file.take(LOG_TAIL).read_to_end(&mut bytes).await?;
        std::io::Result::Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    read.await.unwrap_or_default()
}

pub async fn trigger(
    State(state): State<AppState>,
) -> Result<(StatusCode, Json<UpdateStatus>), ApiError> {
    let up = &state.updater;
    {
        let mut st = up.status.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(st.state, UpdateState::Running) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "an update is already running",
            ));
        }
        let mut last = up.last_trigger.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < COOLDOWN) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "updated too recently",
            ));
        }
        *last = Some(Instant::now());
        // The log of the previous run must not show up as the progress of this one.
        let _ = std::fs::remove_file(state.data_dir.join(LOG_FILE));
        *st = UpdateStatus {
            state: UpdateState::Running,
            started_at_ms: Some(now_ms()),
            finished_at_ms: None,
            exit_code: None,
            log_tail: String::new(),
        };
    }
    let snapshot = up.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let state2 = state.clone();
    tokio::spawn(async move { run_script(state2).await });
    Ok((StatusCode::ACCEPTED, Json(snapshot)))
}

async fn run_script(state: AppState) {
    let log = state.data_dir.join(LOG_FILE);
    let result = async {
        let out = std::fs::File::create(&log)?;
        let err = out.try_clone()?;
        let mut cmd = tokio::process::Command::new(state.update_script.as_path());
        // Build scripts of dependencies run there: do not hand them our secrets.
        for secret in [
            "SYNAPSE_AUTH_TOKEN",
            "SYNAPSE_TOKENS",
            "SYNAPSE_MCP_TOKEN",
            "SYNAPSE_UPDATE_TOKEN",
        ] {
            cmd.env_remove(secret);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
            .await
    }
    .await;
    let tail = log_tail(&log).await;
    let (new_state, code) = match result {
        Ok(s) if s.success() => (UpdateState::Succeeded, s.code()),
        Ok(s) if s.code() == Some(EXIT_UP_TO_DATE) => (UpdateState::UpToDate, s.code()),
        Ok(s) => (UpdateState::Failed, s.code()),
        Err(e) => {
            tracing::error!(error = %e, "could not run the update script");
            (UpdateState::Failed, None)
        }
    };
    {
        let mut st = state
            .updater
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        st.state = new_state;
        st.exit_code = code;
        st.finished_at_ms = Some(now_ms());
        st.log_tail = tail;
    }
    tracing::info!(?new_state, ?code, "update finished");
    if matches!(new_state, UpdateState::Succeeded) {
        // Let clients poll the final status, then exit so systemd restarts the new binary.
        tokio::time::sleep(Duration::from_secs(2)).await;
        state.shutdown.notify_waiters();
        state.shutdown.notify_one();
    }
}

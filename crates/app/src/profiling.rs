//! Профилирование в формате pprof (только dev-маршруты):
//!
//! - `/debug/pprof/heap` — профиль кучи jemalloc (только Linux). Включается при запуске
//!   переменной `_RJEM_MALLOC_CONF=prof:true,prof_active:true,lg_prof_sample:19` (символы
//!   jemalloc с префиксом, поэтому не `MALLOC_CONF`). Просмотр:
//!   `go tool pprof -http=:8080 app.heap`.
//! - `/debug/pprof/profile` — CPU-профиль через `pprof-rs` (Unix: Linux и macOS).
//!   Параметры запроса: `seconds` (по умолчанию 30, диапазон 1..=300) и `frequency`
//!   (по умолчанию 100 Гц, диапазон 1..=1000). Просмотр:
//!   `go tool pprof -http=:8080 app.cpu`.

use adapter_http::problem::Problem;
use axum::extract::Query;
use axum::extract::rejection::QueryRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

/// Длительность CPU-профилирования по умолчанию, как в Go `net/http/pprof`.
const DEFAULT_CPU_SECONDS: u64 = 30;
const MAX_CPU_SECONDS: u64 = 300;
/// Частота сэмплирования CPU по умолчанию (Гц).
const DEFAULT_CPU_FREQUENCY: i32 = 100;
const MAX_CPU_FREQUENCY: i32 = 1000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CpuProfileQuery {
    seconds: Option<u64>,
    frequency: Option<i32>,
}

#[cfg(target_os = "linux")]
pub(crate) async fn heap_profile() -> Response {
    use axum::http::header;

    let Some(ctl) = jemalloc_pprof::PROF_CTL.as_ref() else {
        return inactive();
    };
    let mut ctl = ctl.lock().await;
    if !ctl.activated() {
        return inactive();
    }
    match ctl.dump_pprof() {
        Ok(pprof) => ([(header::CONTENT_TYPE, "application/octet-stream")], pprof).into_response(),
        Err(err) => {
            tracing::error!(error = %format_args!("{err:#}"), "heap profile dump failed");
            Problem::internal().into_response()
        }
    }
}

#[cfg(target_os = "linux")]
fn inactive() -> Response {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "jemalloc heap profiling is not active: start with \
         _RJEM_MALLOC_CONF=prof:true,prof_active:true",
    )
    .into_response()
}

#[cfg(not(target_os = "linux"))]
pub(crate) async fn heap_profile() -> Response {
    Problem::new(
        StatusCode::NOT_IMPLEMENTED,
        "heap profiling is available on Linux only",
    )
    .into_response()
}

#[cfg(unix)]
pub(crate) async fn cpu_profile(query: Result<Query<CpuProfileQuery>, QueryRejection>) -> Response {
    use std::sync::LazyLock;
    use std::time::Duration;

    use axum::http::header;
    use pprof::protos::Message;
    use tokio::sync::Mutex;

    // Одновременно процесс может вести только один сбор CPU-профиля.
    static CPU_PROFILE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    let Ok(Query(params)) = query else {
        return Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid query parameters: expected optional seconds (1..=300) and frequency (1..=1000)",
        )
        .into_response();
    };

    let seconds = params.seconds.unwrap_or(DEFAULT_CPU_SECONDS);
    if !(1..=MAX_CPU_SECONDS).contains(&seconds) {
        return Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("seconds must be between 1 and {MAX_CPU_SECONDS}"),
        )
        .into_response();
    }

    let frequency = params.frequency.unwrap_or(DEFAULT_CPU_FREQUENCY);
    if !(1..=MAX_CPU_FREQUENCY).contains(&frequency) {
        return Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("frequency must be between 1 and {MAX_CPU_FREQUENCY}"),
        )
        .into_response();
    }

    let Ok(_in_progress) = CPU_PROFILE_LOCK.try_lock() else {
        return Problem::new(StatusCode::CONFLICT, "CPU profiling is already in progress")
            .into_response();
    };

    let guard = match pprof::ProfilerGuardBuilder::default()
        .frequency(frequency)
        .blocklist(&["libc", "libgcc", "pthread", "vdso"])
        .build()
    {
        Ok(guard) => guard,
        Err(err) => {
            tracing::error!(error = %err, "failed to start CPU profiler");
            return Problem::internal().into_response();
        }
    };

    tokio::time::sleep(Duration::from_secs(seconds)).await;

    let encoded = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let report = guard.report().build().map_err(|err| err.to_string())?;
        let profile = report.pprof().map_err(|err| err.to_string())?;
        profile.write_to_bytes().map_err(|err| err.to_string())
    })
    .await;

    match encoded {
        Ok(Ok(bytes)) => {
            ([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response()
        }
        Ok(Err(err)) => {
            tracing::error!(error = %err, "CPU profile report failed");
            Problem::internal().into_response()
        }
        Err(err) => {
            tracing::error!(error = %err, "CPU profile blocking task failed");
            Problem::internal().into_response()
        }
    }
}

#[cfg(not(unix))]
pub(crate) async fn cpu_profile(
    _query: Result<Query<CpuProfileQuery>, QueryRejection>,
) -> Response {
    Problem::new(
        StatusCode::NOT_IMPLEMENTED,
        "CPU profiling is available on Unix only",
    )
    .into_response()
}

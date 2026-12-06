//! 道（ルート）と、すべての要求にかける検査。

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Path, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use splitfeed_core::InputId;
use tokio::net::TcpListener;
use tokio_stream::wrappers::WatchStream;
use tokio_stream::{Stream, StreamExt};
use tokio_util::sync::CancellationToken;

use crate::assets::{Assets, content_type};
use crate::auth::{Auth, AuthError, SESSION_TTL};
use crate::extras::RecordingInput;
use crate::guard::{self, CSRF_HEADER, SESSION_COOKIE};
use crate::service::{
    ApiError, DestinationInput, ErrorKind, Service, SetInput, SettingsInput, StartInput,
};

/// 受け取る本文の大きさの上限。設定の変更しか受けないので小さくてよい。
const MAX_BODY: usize = 16 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub service: Arc<Service>,
    pub auth: Arc<Auth>,
    pub assets: Arc<dyn Assets>,
    /// 管理画面を出しているポート。接続元の検査に使う。
    pub port: u16,
    /// 止める合図。状態を流し続ける接続を閉じるのに使う。
    pub shutdown: CancellationToken,
    /// 一回限りのコードが合い鍵に替わったときに呼ぶ。コードを渡すのに使ったファイルを消すため。
    pub on_session_opened: Arc<dyn Fn() + Send + Sync>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/session", get(session_info).post(open_session))
        .route("/api/state", get(state_now))
        .route("/api/events", get(state_stream))
        .route("/api/relay/start", post(relay_start))
        .route("/api/relay/stop", post(relay_stop))
        .route(
            "/api/destinations",
            get(destinations_list).post(destination_create),
        )
        .route(
            "/api/destinations/{id}",
            put(destination_update).delete(destination_delete),
        )
        .route("/api/destinations/{id}/retry", post(destination_retry))
        .route("/api/destinations/{id}/start", post(destination_start))
        .route("/api/broadcast/start", post(broadcast_start))
        .route("/api/broadcast/stop", post(broadcast_stop))
        .route("/api/sets", post(set_create))
        .route("/api/sets/active", post(set_activate))
        .route("/api/sets/{id}", put(set_update).delete(set_delete))
        .route("/api/services", get(services))
        .route("/api/settings", get(settings).put(settings_update))
        .route("/api/settings/recording", put(settings_recording))
        .route("/api/settings/notify", put(settings_notify))
        .route("/api/notify/test", post(notify_test))
        .route("/api/recording/start", post(recording_start))
        .route("/api/recording/stop", post(recording_stop))
        .route("/api/recording/{input}/stop", post(recording_stop_one))
        .route("/api/recording/open-folder", post(recording_open_folder))
        .route("/api/markers", post(marker_add))
        .route("/api/line-check", post(line_check))
        .route("/api/reports", get(reports))
        .route("/api/reports/{id}", get(report))
        .route("/api/ingest", get(ingest_info))
        .route("/api/ingest/key", post(ingest_key))
        .route("/api/diagnostics", get(diagnostics))
        .route("/api/diagnostics/export", post(diagnostics_export))
        .route("/api/{*rest}", get(not_found).post(not_found))
        .fallback(asset)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(state.clone(), gate))
        .with_state(state)
}

/// 待ち受ける。止める合図が来たら戻る。
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    cancel: CancellationToken,
) -> std::io::Result<()> {
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::select! {
        result = axum::serve(listener, app) => result,
        () = cancel.cancelled() => Ok(()),
    }
}

fn error_body(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.kind {
            ErrorKind::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorKind::NotFound => StatusCode::NOT_FOUND,
            ErrorKind::Conflict => StatusCode::CONFLICT,
            ErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (
            status,
            Json(json!({ "error": self.code, "field": self.field })),
        )
            .into_response()
    }
}

/// すべての要求にかける検査：接続元、認証、CSRF。応答には安全のためのヘッダーを足す。
async fn gate(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let mut response = match admit(&state, &request) {
        Ok(()) => next.run(request).await,
        Err(refusal) => refusal,
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn admit(state: &AppState, request: &Request) -> Result<(), Response> {
    let path = request.uri().path();
    let method = request.method();
    let opening_session = *method == Method::POST && path == "/api/session";
    // 接続元の番地は、待ち受けの仕組みが必ず付ける。付いていなければ通さない。
    let Some(ConnectInfo(peer)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        return Err(error_body(StatusCode::FORBIDDEN, "not_loopback"));
    };
    guard::check(
        *peer,
        state.port,
        method,
        request.headers(),
        opening_session,
    )
    .map_err(|refusal| error_body(StatusCode::FORBIDDEN, refusal.code()))?;

    if !path.starts_with("/api/") || opening_session {
        return Ok(());
    }
    let Some(token) = guard::session_token(request.headers()) else {
        return Err(error_body(StatusCode::UNAUTHORIZED, "unauthenticated"));
    };
    if state.auth.session(token).is_none() {
        return Err(error_body(StatusCode::UNAUTHORIZED, "unauthenticated"));
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        let presented = request
            .headers()
            .get(CSRF_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !state.auth.csrf_ok(token, presented) {
            return Err(error_body(StatusCode::FORBIDDEN, "bad_csrf"));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Bootstrap {
    code: String,
}

/// 一回限りのコードを合い鍵に取り替える。
///
/// 応答は小さなページにする。ここで直接 `/` へ飛ばすと、手元のファイルから始まった移動の
/// 続きとみなされ、`SameSite=Strict` のクッキーが付かない。ページを1枚はさんで、
/// 管理画面自身から移動し直す。
async fn open_session(State(state): State<AppState>, Form(form): Form<Bootstrap>) -> Response {
    match state.auth.redeem(&form.code) {
        Ok(session) => {
            (state.on_session_opened)();
            let cookie = format!(
                "{SESSION_COOKIE}={}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
                session.token.expose(),
                SESSION_TTL.as_secs()
            );
            let mut response = Html(
                "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"0;url=/\">\
                 <title>SPLITFEED</title><p><a href=\"/\">SPLITFEED</a></p>",
            )
            .into_response();
            match HeaderValue::from_str(&cookie) {
                Ok(value) => {
                    response.headers_mut().insert(header::SET_COOKIE, value);
                    response
                }
                // 合い鍵は16進の文字だけなので起きない。起きたら、合い鍵なしで通すのではなく失敗にする。
                Err(_) => error_body(StatusCode::INTERNAL_SERVER_ERROR, "session_failed"),
            }
        }
        Err(error) => {
            let (status, retry_after) = match error {
                AuthError::Invalid => (StatusCode::UNAUTHORIZED, None),
                AuthError::Locked { retry_after } => (
                    StatusCode::TOO_MANY_REQUESTS,
                    Some(retry_after.as_secs().max(1)),
                ),
            };
            let mut response = (
                status,
                Html(
                    "<!doctype html><meta charset=\"utf-8\"><title>SPLITFEED</title>\
                     <p>この入口は使えなくなりました。トレイ（メニューバー）の SPLITFEED から「管理画面を開く」を選び直してください。</p>\
                     <p>This link has expired. Choose “Open dashboard” from the SPLITFEED tray icon again.</p>",
                ),
            )
                .into_response();
            if let Some(seconds) = retry_after {
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
            }
            response
        }
    }
}

#[derive(Serialize)]
struct SessionInfo {
    csrf: String,
    app_version: &'static str,
    secrets_persistent: bool,
    /// 画面が残り時間や上限を文にするための値。
    input_reconnect_grace_ms: u64,
    queue_max_age_ms: u64,
    max_destinations: usize,
}

fn millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

async fn session_info(State(state): State<AppState>, request: Request) -> Response {
    // 検査を通っているので、合い鍵は有効。
    let csrf = guard::session_token(request.headers()).and_then(|token| state.auth.session(token));
    match csrf {
        Some(csrf) => {
            let limits = state.service.limits();
            Json(SessionInfo {
                csrf: csrf.expose().to_owned(),
                app_version: env!("CARGO_PKG_VERSION"),
                secrets_persistent: state.service.secrets_persistent(),
                input_reconnect_grace_ms: millis(limits.input_reconnect_grace),
                queue_max_age_ms: millis(limits.queue_max_age),
                max_destinations: limits.max_destinations,
            })
            .into_response()
        }
        None => error_body(StatusCode::UNAUTHORIZED, "unauthenticated"),
    }
}

async fn state_now(State(state): State<AppState>) -> Response {
    Json(state.service.state()).into_response()
}

/// 状態を1秒ごとに流す。
async fn state_stream(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let service = Arc::clone(&state.service);
    let shutdown = state.shutdown.clone();
    let stream = WatchStream::new(service.snapshots())
        .take_while(move |_| !shutdown.is_cancelled())
        .map(move |snapshot| {
            let event = Event::default()
                .event("state")
                .json_data(service.view_of(snapshot))
                // 写しは文字と数だけでできているので、書き出しは失敗しない。
                .unwrap_or_else(|_| Event::default().event("error").data("serialize"));
            Ok(event)
        });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn relay_start(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.start_relay()?;
    Ok(StatusCode::ACCEPTED)
}

async fn relay_stop(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.stop_relay()?;
    Ok(StatusCode::ACCEPTED)
}

/// 保存を伴う操作を、ほかの仕事を待たせない場所で行う。
async fn blocking<T, F>(service: Arc<Service>, work: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&Service) -> Result<T, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(move || work(&service))
        .await
        .map_err(|_| ApiError {
            kind: ErrorKind::Internal,
            code: "internal",
            field: None,
        })?
}

async fn destinations_list(State(state): State<AppState>) -> Result<Response, ApiError> {
    let list = blocking(state.service, |service| Ok(service.destinations())).await?;
    Ok(Json(list).into_response())
}

async fn destination_create(
    State(state): State<AppState>,
    Json(input): Json<DestinationInput>,
) -> Result<Response, ApiError> {
    let created = blocking(state.service, move |service| {
        service.create_destination(&input)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

async fn destination_update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<DestinationInput>,
) -> Result<Response, ApiError> {
    let updated = blocking(state.service, move |service| {
        service.update_destination(&id, &input)
    })
    .await?;
    Ok(Json(updated).into_response())
}

async fn destination_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking(state.service, move |service| {
        service.delete_destination(&id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn destination_retry(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.service.retry_destination(&id)?;
    Ok(StatusCode::ACCEPTED)
}

async fn destination_start(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<StartInput>,
) -> Result<StatusCode, ApiError> {
    state.service.start_destination(&id, input)?;
    Ok(StatusCode::ACCEPTED)
}

async fn broadcast_start(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.start_broadcast()?;
    Ok(StatusCode::ACCEPTED)
}

async fn broadcast_stop(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.stop_broadcast()?;
    Ok(StatusCode::ACCEPTED)
}

async fn set_create(
    State(state): State<AppState>,
    Json(input): Json<SetInput>,
) -> Result<Response, ApiError> {
    let created = blocking(state.service, move |service| service.create_set(&input)).await?;
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

async fn set_update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<SetInput>,
) -> Result<Response, ApiError> {
    let updated = blocking(state.service, move |service| {
        service.update_set(&id, &input)
    })
    .await?;
    Ok(Json(updated).into_response())
}

async fn set_delete(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    blocking(state.service, move |service| service.delete_set(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActiveSet {
    /// 使う配信セット。`null` は「有効な配信先すべて」。
    id: Option<String>,
}

async fn set_activate(
    State(state): State<AppState>,
    Json(request): Json<ActiveSet>,
) -> Result<StatusCode, ApiError> {
    blocking(state.service, move |service| {
        service.activate_set(request.id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn services(State(state): State<AppState>) -> Response {
    Json(state.service.services()).into_response()
}

async fn settings_update(
    State(state): State<AppState>,
    Json(input): Json<SettingsInput>,
) -> Result<StatusCode, ApiError> {
    blocking(state.service, move |service| {
        service.update_settings(&input)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn settings(State(state): State<AppState>) -> Result<Response, ApiError> {
    // 空き容量を OS に聞くので、ほかの仕事を待たせない場所で行う。
    let view = blocking(state.service, |service| Ok(service.settings())).await?;
    Ok(Json(view).into_response())
}

async fn settings_recording(
    State(state): State<AppState>,
    Json(input): Json<RecordingInput>,
) -> Result<Response, ApiError> {
    let view = blocking(state.service, move |service| {
        service.update_recording(&input)
    })
    .await?;
    Ok(Json(view).into_response())
}

async fn settings_notify(
    State(state): State<AppState>,
    Json(input): Json<splitfeed_config::NotifySettings>,
) -> Result<Response, ApiError> {
    let view = blocking(state.service, move |service| service.update_notify(input)).await?;
    Ok(Json(view).into_response())
}

async fn notify_test(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    blocking(state.service, |service| service.test_notification()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn recording_open_folder(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    blocking(state.service, |service| service.open_recording_folder()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn recording_start(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.start_recording()?;
    Ok(StatusCode::ACCEPTED)
}

async fn recording_stop_one(
    State(state): State<AppState>,
    Path(input): Path<splitfeed_core::InputId>,
) -> Result<StatusCode, ApiError> {
    state.service.stop_recording_of(input)?;
    Ok(StatusCode::ACCEPTED)
}

async fn recording_stop(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    state.service.stop_recording()?;
    Ok(StatusCode::ACCEPTED)
}

async fn marker_add(State(state): State<AppState>) -> Result<Response, ApiError> {
    let marker = blocking(state.service, |service| service.mark()).await?;
    Ok((StatusCode::CREATED, Json(marker)).into_response())
}

async fn line_check(State(state): State<AppState>) -> Result<Response, ApiError> {
    Ok(Json(state.service.line_check().await?).into_response())
}

async fn reports(State(state): State<AppState>) -> Result<Response, ApiError> {
    let list = blocking(state.service, |service| service.reports()).await?;
    Ok(Json(list).into_response())
}

async fn report(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let found = blocking(state.service, move |service| service.report(&id)).await?;
    Ok(Json(found).into_response())
}

async fn ingest_info(State(state): State<AppState>) -> Response {
    Json(state.service.ingest()).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyRequest {
    input: InputId,
}

async fn ingest_key(
    State(state): State<AppState>,
    Json(request): Json<KeyRequest>,
) -> Result<Response, ApiError> {
    let key = blocking(state.service, move |service| {
        service.regenerate_input_key(request.input)
    })
    .await?;
    Ok(Json(key).into_response())
}

async fn diagnostics(State(state): State<AppState>) -> Response {
    Json(state.service.diagnostics()).into_response()
}

async fn diagnostics_export(State(state): State<AppState>) -> Response {
    let export = state.service.export_diagnostics();
    let mut response = Json(export).into_response();
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"splitfeed-diagnostics.json\""),
    );
    response
}

async fn not_found() -> Response {
    error_body(StatusCode::NOT_FOUND, "not_found")
}

/// 画面のファイルを返す。
async fn asset(State(state): State<AppState>, method: Method, uri: Uri) -> Response {
    if !matches!(method, Method::GET | Method::HEAD) {
        return error_body(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    }
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    match state.assets.get(path) {
        Some(bytes) => (
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type(path)),
            )],
            bytes.into_owned(),
        )
            .into_response(),
        None => error_body(StatusCode::NOT_FOUND, "not_found"),
    }
}

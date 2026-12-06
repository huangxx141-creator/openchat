//! OpenChat 驿站 `/v1` 四个公开 HTTP 端点与脱敏观测中间件。
//!
//! 严格安全约定：
//! - 仅暴露冻结的四条路由：`/v1/envelopes`、`/v1/inbox`、`/v1/receipts`、`/v1/health`；
//! - 所有 JSON 反序列化均通过受限字节流手动解析，绝不把请求体或未知字段内容回显到错误响应或日志中；
//! - 结构化日志仅输出 `method`、`route`、`status`、`error_code`、`latency_ms`、`request_id`，
//!   绝不输出密文、明文、来源 IP、推送令牌、信箱句柄或用户标识。

use std::sync::{Arc, RwLock};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::RngCore;
use weiyi_protocol::capability::{
    parse_bearer_token, require_ack_scope, require_read_scope, require_write_scope,
    verify_capability_token, CapabilityClaims, CapabilityKeyRing, CapabilityScope, WriteGrantKind,
};
use weiyi_protocol::constants::{
    PATH_GET_HEALTH, PATH_GET_INBOX, PATH_POST_ENVELOPES, PATH_POST_RECEIPTS, PROTOCOL_VERSION,
};
use weiyi_protocol::error::{ApiErrorResponse, ErrorCode, ProtocolError};
use weiyi_protocol::wire::{
    validate_relay_clock, ClockHealth, EnvelopeAcceptStatus, GetInboxQuery, GetInboxResponse,
    HealthResponse, HealthStatus, InboxItem, PostEnvelopeRequest, PostEnvelopeResponse,
    PostReceiptRequest, PostReceiptResponse,
};

use crate::clock::Clock;
use crate::config::RelayLimits;
use crate::metrics::RelayMetrics;
use crate::ratelimit::RateLimiter;
use crate::storage::{AcceptEnvelopeInput, RelayStorage, StorageError};

const CLOCK_UNTRUSTED_RETRY_AFTER_SECS: u64 = 30;
const MAX_RECEIPT_BODY_BYTES: usize = 16 * 1024;
const JSON_CONTENT_TYPE: &str = "application/json; charset=utf-8";

/// HTTP 服务共享运行状态。
#[derive(Debug)]
pub struct RelayState {
    pub relay_id: String,
    pub limits: RelayLimits,
    pub clock: Arc<dyn Clock>,
    pub storage: Arc<RelayStorage>,
    pub key_ring: Arc<RwLock<CapabilityKeyRing>>,
    pub rate_limiter: Arc<RateLimiter>,
    pub metrics: Arc<RelayMetrics>,
}

/// 供脱敏日志中间件读取的静态错误码标签扩展。
#[derive(Clone, Copy)]
struct LoggedErrorCode(&'static str);

/// 构造挂载四条标准 `/v1` 路由与脱敏日志中间件的 Axum Router。
pub fn build_router(state: Arc<RelayState>) -> Router {
    Router::new()
        .route(PATH_POST_ENVELOPES, post(handle_post_envelopes))
        .route(PATH_GET_INBOX, get(handle_get_inbox))
        .route(PATH_POST_RECEIPTS, post(handle_post_receipts))
        .route(PATH_GET_HEALTH, get(handle_get_health))
        .fallback(handle_not_found)
        .layer(middleware::from_fn(sanitized_request_logging))
        .with_state(state)
}

async fn sanitized_request_logging(req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    // 严格映射为静态路由名，避免将任何查询字符串或路径参数写入日志。
    let route_label = match req.uri().path() {
        PATH_POST_ENVELOPES => PATH_POST_ENVELOPES,
        PATH_GET_INBOX => PATH_GET_INBOX,
        PATH_POST_RECEIPTS => PATH_POST_RECEIPTS,
        PATH_GET_HEALTH => PATH_GET_HEALTH,
        _ => "unknown",
    };

    let response = next.run(req).await;
    let status = response.status().as_u16();
    let error_code = response
        .extensions()
        .get::<LoggedErrorCode>()
        .map(|e| e.0)
        .unwrap_or("none");
    let latency_ms = start.elapsed().as_millis() as u64;

    if status >= 500 {
        tracing::warn!(
            method = %method,
            route = route_label,
            status = status,
            error_code = error_code,
            latency_ms = latency_ms,
            "relay_request"
        );
    } else {
        tracing::info!(
            method = %method,
            route = route_label,
            status = status,
            error_code = error_code,
            latency_ms = latency_ms,
            "relay_request"
        );
    }

    response
}

async fn handle_not_found() -> Response {
    json_error(
        None,
        ErrorCode::InvalidRequest,
        "endpoint not found",
        None,
        gen_request_id(),
    )
}

/// `POST /v1/envelopes`：持久接纳外层不透明密文信封。
async fn handle_post_envelopes(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let req_id = gen_request_id();

    let now_ms = match checked_now_ms(&state) {
        Ok(ts) => ts,
        Err(()) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::ClockUntrusted,
                "relay local clock is untrusted",
                Some(CLOCK_UNTRUSTED_RETRY_AFTER_SECS),
                req_id,
            );
        }
    };

    // 1) 校验 Write 能力令牌与持久化撤销/轮换版本
    let claims = match authenticate_bearer(&state, &headers, now_ms) {
        Ok(c) => c,
        Err((code, msg)) => return json_error(Some(&state.metrics), code, msg, None, req_id),
    };

    if !matches!(claims.scope, CapabilityScope::Write { .. }) {
        return json_error(
            Some(&state.metrics),
            ErrorCode::ForbiddenScope,
            "write capability token required",
            None,
            req_id,
        );
    }

    if let Err(resp) = check_mailbox_key_version(&state, &claims, "write", &req_id) {
        return resp;
    }

    // 2) 限流检查（按 token_id 哈希桶）
    if let Err(exceeded) = state.rate_limiter.check_and_record(
        "post_envelopes",
        &claims.token_id,
        state.limits.rate_limit_post_per_window,
        now_ms,
    ) {
        return json_error(
            Some(&state.metrics),
            ErrorCode::RateLimited,
            "rate limit exceeded",
            Some(exceeded.retry_after_secs),
            req_id,
        );
    }

    // 3) 预检查 HTTP JSON 请求体体积，拒绝超大垃圾包
    let max_body_bytes = state
        .limits
        .max_envelope_bytes
        .div_ceil(3)
        .saturating_mul(4)
        .saturating_add(4_096);
    if body.len() > max_body_bytes {
        return json_error(
            Some(&state.metrics),
            ErrorCode::PayloadTooLarge,
            "request body exceeds maximum allowed size",
            None,
            req_id,
        );
    }

    // 4) 严格按 6 字段外层信封反序列化（`deny_unknown_fields` 拒收任何额外明文字段）
    let req: PostEnvelopeRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InvalidRequest,
                "invalid envelope json or unexpected fields",
                None,
                req_id,
            );
        }
    };

    // 5) 根据写授权细分类型计算有效单封体积上限
    let mut effective_max_payload = state.limits.max_envelope_bytes;
    if let CapabilityScope::Write {
        grant: WriteGrantKind::TempInvite { .. },
    } = &claims.scope
    {
        effective_max_payload =
            effective_max_payload.min(state.limits.temp_invite_max_payload_bytes);
    }
    if let Some(token_max) = claims.max_payload_bytes {
        effective_max_payload = effective_max_payload.min(token_max);
    }

    // 校验信箱归属与写权限范围
    let grant = match require_write_scope(&claims, &req.mailbox_handle, req.payload_len) {
        Ok(g) => g.clone(),
        Err(err) => {
            return map_protocol_error(&state.metrics, err, req_id);
        }
    };

    // 校验外层信封字段、Base64 与长度一致性（绝不解析密文正文）
    let validated = match req.validate(effective_max_payload) {
        Ok(v) => v,
        Err(err) => {
            return map_protocol_error(&state.metrics, err, req_id);
        }
    };

    let invite_quota = match grant {
        WriteGrantKind::TempInvite { max_envelopes } => {
            Some((claims.token_id.clone(), max_envelopes))
        }
        WriteGrantKind::Contact
        | WriteGrantKind::Group { .. }
        | WriteGrantKind::GroupReceipt { .. } => None,
    };

    // 6) 阻塞池内执行 SQLite 原子落盘
    let signing_key = {
        let ring = state
            .key_ring
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ring.active_key().clone()
    };

    let storage = Arc::clone(&state.storage);
    let version = req.version;
    let delivery_id = req.delivery_id.clone();
    let mailbox_handle = req.mailbox_handle.clone();
    let expires_at_ms = req.expires_at_ms;
    let decoded_ciphertext = validated.decoded_ciphertext;
    let payload_sha256_hex = validated.payload_sha256_hex;

    let outcome_res = tokio::task::spawn_blocking(move || {
        let input = AcceptEnvelopeInput {
            version,
            mailbox_handle: &mailbox_handle,
            delivery_id: &delivery_id,
            expires_at_ms,
            ciphertext: &decoded_ciphertext,
            payload_sha256_hex: &payload_sha256_hex,
            invite_quota: invite_quota.as_ref().map(|(tid, cap)| (tid.as_str(), *cap)),
        };
        storage.accept_envelope(&input, &signing_key, now_ms)
    })
    .await;

    let outcome = match outcome_res {
        Ok(Ok(o)) => o,
        Ok(Err(err)) => return map_storage_error(&state, err, req_id),
        Err(_) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InternalError,
                "internal storage task failed",
                Some(5),
                req_id,
            );
        }
    };

    let http_status = match outcome.status {
        EnvelopeAcceptStatus::Accepted => {
            state.metrics.inc_accepted();
            StatusCode::CREATED
        }
        EnvelopeAcceptStatus::DuplicateIdempotent => {
            state.metrics.inc_idempotent();
            StatusCode::OK
        }
        EnvelopeAcceptStatus::AlreadyAcknowledged => {
            state.metrics.inc_tombstone_hit();
            StatusCode::OK
        }
    };

    let resp_body = PostEnvelopeResponse {
        version: PROTOCOL_VERSION,
        relay_id: state.relay_id.clone(),
        delivery_id: req.delivery_id,
        mailbox_handle: req.mailbox_handle,
        status: outcome.status,
        accepted_at_ms: outcome.accepted_at_ms,
        effective_expires_at_ms: outcome.effective_expires_at_ms,
        ack_token: outcome.ack_token,
    };

    json_ok(http_status, &resp_body)
}

/// `GET /v1/inbox?cursor=...&limit=...`：稳定游标分页拉取未到期信封（至少一次交付）。
async fn handle_get_inbox(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let req_id = gen_request_id();

    let now_ms = match checked_now_ms(&state) {
        Ok(ts) => ts,
        Err(()) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::ClockUntrusted,
                "relay local clock is untrusted",
                Some(CLOCK_UNTRUSTED_RETRY_AFTER_SECS),
                req_id,
            );
        }
    };

    // 1) 校验 Read 能力令牌（无权或无效统一返回 401/403，不泄露信箱存在性）
    let claims = match authenticate_bearer(&state, &headers, now_ms) {
        Ok(c) => c,
        Err((code, msg)) => return json_error(Some(&state.metrics), code, msg, None, req_id),
    };

    if let Err(err) = require_read_scope(&claims, None, None) {
        return map_protocol_error(&state.metrics, err, req_id);
    }

    if let Err(resp) = check_mailbox_key_version(&state, &claims, "read", &req_id) {
        return resp;
    }

    let device_id = match claims.device_id.as_deref() {
        Some(d) => d.to_string(),
        None => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::ForbiddenScope,
                "device binding required",
                None,
                req_id,
            );
        }
    };

    // 2) 校验单活动设备归属绑定
    {
        let storage = Arc::clone(&state.storage);
        let mb = claims.mailbox_handle.clone();
        let dev = device_id.clone();
        match tokio::task::spawn_blocking(move || {
            storage.verify_or_bind_mailbox_device(&mb, &dev, now_ms)
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return map_storage_error(&state, err, req_id),
            Err(_) => {
                return json_error(
                    Some(&state.metrics),
                    ErrorCode::InternalError,
                    "internal storage task failed",
                    Some(5),
                    req_id,
                );
            }
        }
    }

    // 3) 限流检查
    if let Err(exceeded) = state.rate_limiter.check_and_record(
        "get_inbox",
        &claims.mailbox_handle,
        state.limits.rate_limit_get_per_window,
        now_ms,
    ) {
        return json_error(
            Some(&state.metrics),
            ErrorCode::RateLimited,
            "rate limit exceeded",
            Some(exceeded.retry_after_secs),
            req_id,
        );
    }

    // 4) 严格解析 cursor / limit 查询参数（拒绝未知参数与非法整数）
    let query = match parse_inbox_query(uri.query()) {
        Ok(q) => q,
        Err(()) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InvalidRequest,
                "invalid cursor or limit query parameter",
                None,
                req_id,
            );
        }
    };

    let (cursor, requested_limit) = match query.normalized() {
        Ok(pair) => pair,
        Err(err) => return map_protocol_error(&state.metrics, err, req_id),
    };
    let effective_limit = if query.limit.is_none() {
        state.limits.default_page_limit
    } else if requested_limit > state.limits.max_page_limit {
        return json_error(
            Some(&state.metrics),
            ErrorCode::InvalidRequest,
            "limit exceeds relay maximum page size",
            None,
            req_id,
        );
    } else {
        requested_limit
    };

    // 5) 读路径拉取未过期信封
    let storage = Arc::clone(&state.storage);
    let mailbox_handle = claims.mailbox_handle.clone();
    let page = match tokio::task::spawn_blocking(move || {
        storage.fetch_inbox(&mailbox_handle, cursor, effective_limit, now_ms)
    })
    .await
    {
        Ok(Ok(p)) => p,
        Ok(Err(err)) => return map_storage_error(&state, err, req_id),
        Err(_) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InternalError,
                "internal storage task failed",
                Some(5),
                req_id,
            );
        }
    };

    state.metrics.inc_inbox_fetch();

    let items: Vec<InboxItem> = page
        .items
        .into_iter()
        .map(|env| InboxItem {
            cursor: env.seq,
            version: env.version,
            delivery_id: env.delivery_id,
            mailbox_handle: env.mailbox_handle,
            accepted_at_ms: env.accepted_at_ms,
            expires_at_ms: env.expires_at_ms,
            payload_len: env.payload_len,
            ciphertext_b64: STANDARD.encode(&env.ciphertext),
            ack_token: env.ack_token,
        })
        .collect();

    let resp_body = GetInboxResponse {
        version: PROTOCOL_VERSION,
        relay_id: state.relay_id.clone(),
        mailbox_handle: claims.mailbox_handle,
        server_time_ms: now_ms,
        items,
        next_cursor: page.next_cursor,
        has_more: page.has_more,
    };

    json_ok(StatusCode::OK, &resp_body)
}

/// `POST /v1/receipts`：双因子绑定校验（Ack 令牌 + 副本 `ack_token`）并幂等清理密文写入防复活墓碑。
async fn handle_post_receipts(
    State(state): State<Arc<RelayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let req_id = gen_request_id();

    let now_ms = match checked_now_ms(&state) {
        Ok(ts) => ts,
        Err(()) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::ClockUntrusted,
                "relay local clock is untrusted",
                Some(CLOCK_UNTRUSTED_RETRY_AFTER_SECS),
                req_id,
            );
        }
    };

    // 1) 校验 Ack 能力令牌
    let claims = match authenticate_bearer(&state, &headers, now_ms) {
        Ok(c) => c,
        Err((code, msg)) => return json_error(Some(&state.metrics), code, msg, None, req_id),
    };

    if !matches!(claims.scope, CapabilityScope::Ack) {
        return json_error(
            Some(&state.metrics),
            ErrorCode::ForbiddenScope,
            "ack capability token required",
            None,
            req_id,
        );
    }

    if let Err(resp) = check_mailbox_key_version(&state, &claims, "ack", &req_id) {
        return resp;
    }

    // 2) 限流检查
    if let Err(exceeded) = state.rate_limiter.check_and_record(
        "post_receipts",
        &claims.mailbox_handle,
        state.limits.rate_limit_receipt_per_window,
        now_ms,
    ) {
        return json_error(
            Some(&state.metrics),
            ErrorCode::RateLimited,
            "rate limit exceeded",
            Some(exceeded.retry_after_secs),
            req_id,
        );
    }

    // 3) 解析请求体
    if body.len() > MAX_RECEIPT_BODY_BYTES {
        return json_error(
            Some(&state.metrics),
            ErrorCode::PayloadTooLarge,
            "receipt body too large",
            None,
            req_id,
        );
    }

    let req: PostReceiptRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(_) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InvalidRequest,
                "invalid receipt json or unexpected fields",
                None,
                req_id,
            );
        }
    };

    if let Err(err) = req.validate() {
        return map_protocol_error(&state.metrics, err, req_id);
    }

    // 4) 校验节点、信箱与设备多重绑定
    if req.relay_id != state.relay_id {
        return json_error(
            Some(&state.metrics),
            ErrorCode::ForbiddenScope,
            "receipt relay_id does not match this relay",
            None,
            req_id,
        );
    }

    if let Err(err) = require_ack_scope(&claims, &state.relay_id, &req.mailbox_handle, None) {
        return map_protocol_error(&state.metrics, err, req_id);
    }

    let device_id = match claims.device_id.as_deref() {
        Some(d) => d.to_string(),
        None => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::ForbiddenScope,
                "ack token missing device binding",
                None,
                req_id,
            );
        }
    };

    let key_ring_snapshot = {
        let ring = state
            .key_ring
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ring.clone()
    };

    let storage = Arc::clone(&state.storage);
    let mailbox_handle = req.mailbox_handle.clone();
    let delivery_id = req.delivery_id.clone();
    let ack_token = req.ack_token.clone();

    let outcome = match tokio::task::spawn_blocking(move || {
        storage.verify_or_bind_mailbox_device(&mailbox_handle, &device_id, now_ms)?;
        storage.ack_receipt(
            &mailbox_handle,
            &delivery_id,
            &ack_token,
            &key_ring_snapshot,
            now_ms,
        )
    })
    .await
    {
        Ok(Ok(o)) => o,
        Ok(Err(err)) => return map_storage_error(&state, err, req_id),
        Err(_) => {
            return json_error(
                Some(&state.metrics),
                ErrorCode::InternalError,
                "internal storage task failed",
                Some(5),
                req_id,
            );
        }
    };

    state.metrics.inc_receipt_acked();

    let resp_body = PostReceiptResponse {
        version: PROTOCOL_VERSION,
        relay_id: state.relay_id.clone(),
        mailbox_handle: req.mailbox_handle,
        delivery_id: req.delivery_id,
        status: outcome.status,
        tombstone_until_ms: outcome.tombstone_until_ms,
    };

    json_ok(StatusCode::OK, &resp_body)
}

/// `GET /v1/health`：公开只读脱敏健康检查与聚合统计（绝不列出信箱、IP 或用户标识）。
async fn handle_get_health(State(state): State<Arc<RelayState>>) -> Response {
    let req_id = gen_request_id();
    let now_ms = state.clock.now_ms();
    let clock_trusted = state.clock.is_trusted() && validate_relay_clock(now_ms).is_ok();

    let storage = Arc::clone(&state.storage);
    let storage_snap =
        match tokio::task::spawn_blocking(move || storage.health_snapshot(now_ms)).await {
            Ok(Ok(snap)) => snap,
            _ => {
                return json_error(
                    Some(&state.metrics),
                    ErrorCode::InternalError,
                    "health query failed",
                    Some(5),
                    req_id,
                );
            }
        };

    let metrics_snap = state.metrics.snapshot();
    let reclaim_lag_ms = metrics_snap
        .last_reclaim_lag_ms
        .max(storage_snap.pending_reclaim_lag_ms);

    let clock_health = if clock_trusted {
        ClockHealth::Healthy
    } else {
        ClockHealth::Untrusted
    };

    let status = if !clock_trusted {
        HealthStatus::ClockUntrusted
    } else if storage_snap.quota_high_watermark_active {
        HealthStatus::Degraded
    } else {
        HealthStatus::Ok
    };

    let resp_body = HealthResponse {
        status,
        version: PROTOCOL_VERSION,
        relay_id: state.relay_id.clone(),
        server_time_ms: now_ms,
        clock_health,
        queued_envelopes: storage_snap.queued_envelopes,
        queued_bytes: storage_snap.queued_bytes,
        rejected_total: metrics_snap.rejected_total,
        oldest_envelope_age_ms: storage_snap.oldest_envelope_age_ms,
        reclaim_lag_ms,
        quota_high_watermark_active: storage_snap.quota_high_watermark_active,
    };

    json_ok(StatusCode::OK, &resp_body)
}

fn checked_now_ms(state: &RelayState) -> Result<u64, ()> {
    let now_ms = state.clock.now_ms();
    if !state.clock.is_trusted() || validate_relay_clock(now_ms).is_err() {
        return Err(());
    }
    Ok(now_ms)
}

fn authenticate_bearer(
    state: &RelayState,
    headers: &HeaderMap,
    now_ms: u64,
) -> Result<CapabilityClaims, (ErrorCode, &'static str)> {
    let raw_header = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or((ErrorCode::Unauthorized, "missing authorization header"))?;
    let token = parse_bearer_token(raw_header).map_err(|_| {
        (
            ErrorCode::Unauthorized,
            "invalid bearer authorization header",
        )
    })?;

    let ring = state
        .key_ring
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    verify_capability_token(
        token,
        &ring,
        &state.relay_id,
        now_ms,
        state.storage.as_ref(),
    )
    .map_err(|err| match err {
        ProtocolError::ForbiddenScope(_) => {
            (ErrorCode::ForbiddenScope, "forbidden capability scope")
        }
        ProtocolError::TokenExpired { .. } => (ErrorCode::Expired, "capability token expired"),
        ProtocolError::TokenRevoked(_) => (ErrorCode::Unauthorized, "capability token revoked"),
        _ => (ErrorCode::Unauthorized, "invalid capability token"),
    })
}

fn check_mailbox_key_version(
    state: &RelayState,
    claims: &CapabilityClaims,
    scope: &str,
    req_id: &str,
) -> Result<(), Response> {
    let min_ver = match state
        .storage
        .min_mailbox_key_version(&claims.mailbox_handle, scope)
    {
        Ok(v) => v,
        Err(_) => {
            return Err(json_error(
                Some(&state.metrics),
                ErrorCode::InternalError,
                "failed to verify token rotation state",
                Some(5),
                req_id.to_string(),
            ));
        }
    };
    if claims.key_version < min_ver {
        return Err(json_error(
            Some(&state.metrics),
            ErrorCode::Unauthorized,
            "capability token superseded by key rotation",
            None,
            req_id.to_string(),
        ));
    }
    Ok(())
}

fn parse_inbox_query(raw_query: Option<&str>) -> Result<GetInboxQuery, ()> {
    let Some(q) = raw_query else {
        return Ok(GetInboxQuery::default());
    };
    if q.is_empty() {
        return Ok(GetInboxQuery::default());
    }
    let mut cursor: Option<u64> = None;
    let mut limit: Option<u32> = None;
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').ok_or(())?;
        match k {
            "cursor" => {
                if cursor.is_some() {
                    return Err(());
                }
                cursor = Some(v.parse::<u64>().map_err(|_| ())?);
            }
            "limit" => {
                if limit.is_some() {
                    return Err(());
                }
                limit = Some(v.parse::<u32>().map_err(|_| ())?);
            }
            _ => return Err(()),
        }
    }
    Ok(GetInboxQuery { cursor, limit })
}

fn map_protocol_error(metrics: &RelayMetrics, err: ProtocolError, req_id: String) -> Response {
    let code = err.to_error_code();
    let retry_after = if code == ErrorCode::ClockUntrusted {
        Some(CLOCK_UNTRUSTED_RETRY_AFTER_SECS)
    } else {
        None
    };
    // 响应文本保持脱敏，不回显用户载荷或敏感字段值。
    let message = match code {
        ErrorCode::PayloadTooLarge => "payload exceeds maximum allowed size",
        ErrorCode::Expired => "envelope or token has expired",
        ErrorCode::ClockUntrusted => "relay local clock is untrusted",
        ErrorCode::Unauthorized => "unauthorized",
        ErrorCode::ForbiddenScope => "forbidden scope or binding mismatch",
        ErrorCode::InvalidRequest => "invalid request fields or clock window",
        ErrorCode::ConflictPayload => "conflict payload digest",
        ErrorCode::QuotaExceeded => "quota exceeded",
        ErrorCode::RateLimited => "rate limited",
        ErrorCode::InternalError => "internal error",
    };
    json_error(Some(metrics), code, message, retry_after, req_id)
}

fn map_storage_error(state: &RelayState, err: StorageError, req_id: String) -> Response {
    match err {
        StorageError::Protocol(perr) => map_protocol_error(&state.metrics, perr, req_id),
        StorageError::ConflictPayload => json_error(
            Some(&state.metrics),
            ErrorCode::ConflictPayload,
            "delivery_id already accepted with a different ciphertext digest",
            None,
            req_id,
        ),
        StorageError::QuotaExceeded => json_error(
            Some(&state.metrics),
            ErrorCode::QuotaExceeded,
            "relay or mailbox quota high watermark reached; existing unexpired envelopes preserved",
            Some(state.limits.quota_retry_after_secs),
            req_id,
        ),
        StorageError::InvalidAckToken | StorageError::WrongDeviceBinding => json_error(
            Some(&state.metrics),
            ErrorCode::ForbiddenScope,
            "receipt credential or device binding mismatch",
            None,
            req_id,
        ),
        StorageError::Io(_) | StorageError::Sqlite(_) | StorageError::RelayIdMismatch { .. } => {
            json_error(
                Some(&state.metrics),
                ErrorCode::InternalError,
                "relay storage error",
                Some(5),
                req_id,
            )
        }
    }
}

fn json_ok<T: serde::Serialize>(status: StatusCode, body: &T) -> Response {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = (status, payload).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
    resp
}

fn json_error(
    metrics: Option<&RelayMetrics>,
    code: ErrorCode,
    message: &str,
    retry_after_secs: Option<u64>,
    request_id: String,
) -> Response {
    if let Some(m) = metrics {
        m.record_rejection(code);
    }

    let mut body = ApiErrorResponse::new(code, message).with_request_id(request_id);
    if let Some(secs) = retry_after_secs {
        body = body.with_retry_after(secs);
    }

    let status =
        StatusCode::from_u16(code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let payload = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = (status, payload).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
    if let Some(secs) = retry_after_secs {
        if let Ok(val) = HeaderValue::from_str(&secs.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
    }
    resp.extensions_mut()
        .insert(LoggedErrorCode(error_code_label(code)));
    resp
}

fn error_code_label(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::QuotaExceeded => "quota_exceeded",
        ErrorCode::RateLimited => "rate_limited",
        ErrorCode::ConflictPayload => "conflict_payload",
        ErrorCode::Unauthorized => "unauthorized",
        ErrorCode::ForbiddenScope => "forbidden_scope",
        ErrorCode::Expired => "expired",
        ErrorCode::ClockUntrusted => "clock_untrusted",
        ErrorCode::PayloadTooLarge => "payload_too_large",
        ErrorCode::InvalidRequest => "invalid_request",
        ErrorCode::InternalError => "internal_error",
    }
}

fn gen_request_id() -> String {
    let mut bytes = [0u8; 8];
    rand::rng().fill_bytes(&mut bytes);
    format!("req_{}", hex::encode(bytes))
}

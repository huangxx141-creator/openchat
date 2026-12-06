//! 驿站 HTTP/HTTPS 传输客户端抽象与实现。
//!
//! 严格对接 `weiyi-protocol` 冻结的 4 个 `/v1` 端点：
//! - `POST /v1/envelopes`
//! - `GET /v1/inbox?cursor=...&limit=...`
//! - `POST /v1/receipts`
//! - `GET /v1/health`

use std::time::Duration;

use reqwest::blocking::Client as BlockingHttpClient;
use thiserror::Error;
use weiyi_protocol::{
    ApiErrorResponse, ErrorCode, GetInboxQuery, GetInboxResponse, HealthResponse, PATH_GET_HEALTH,
    PATH_GET_INBOX, PATH_POST_ENVELOPES, PATH_POST_RECEIPTS, PostEnvelopeRequest,
    PostEnvelopeResponse, PostReceiptRequest, PostReceiptResponse, validate_relay_base_url,
};

/// 传输层错误（区分离线、网络不可达与驿站返回的结构化错误码）。
#[derive(Debug, Error, Clone)]
pub enum TransportError {
    #[error("客户端处于离线状态")]
    Offline,

    #[error("无效的驿站地址: {0}")]
    InvalidUrl(String),

    #[error("网络连接或超时失败: {0}")]
    Network(String),

    #[error("驿站返回错误 (HTTP {http_status}, code={:?}): {}", body.error_code, body.message)]
    Api {
        http_status: u16,
        body: ApiErrorResponse,
    },

    #[error("驿站响应解析失败 (HTTP {http_status}): {detail}")]
    Decode { http_status: u16, detail: String },
}

impl TransportError {
    /// 判断是否属于可退避重试的暂时性传输故障。
    pub fn is_retryable(&self) -> bool {
        match self {
            TransportError::Offline | TransportError::Network(_) => true,
            TransportError::Api { body, .. } => body.error_code.is_retryable(),
            TransportError::InvalidUrl(_) | TransportError::Decode { .. } => false,
        }
    }

    /// 提取结构化错误码（若存在）。
    pub fn error_code(&self) -> Option<ErrorCode> {
        match self {
            TransportError::Api { body, .. } => Some(body.error_code),
            _ => None,
        }
    }
}

/// 驿站传输层接口：生产使用 `HttpRelayTransport`，测试亦可无缝对接真实本地 `weiyi-relay` 或受控桩。
pub trait RelayTransport: Send + Sync {
    fn post_envelope(
        &self,
        base_url: &str,
        write_token: &str,
        req: &PostEnvelopeRequest,
    ) -> Result<PostEnvelopeResponse, TransportError>;

    fn get_inbox(
        &self,
        base_url: &str,
        read_token: &str,
        query: GetInboxQuery,
    ) -> Result<GetInboxResponse, TransportError>;

    fn post_receipt(
        &self,
        base_url: &str,
        ack_token_bearer: &str,
        req: &PostReceiptRequest,
    ) -> Result<PostReceiptResponse, TransportError>;

    fn get_health(&self, base_url: &str) -> Result<HealthResponse, TransportError>;
}

/// 基于 `reqwest::blocking` + `rustls` 的真实 HTTPS/HTTP 驿站传输客户端。
#[derive(Debug, Clone)]
pub struct HttpRelayTransport {
    client: BlockingHttpClient,
    allow_insecure_localhost: bool,
}

impl HttpRelayTransport {
    /// 创建默认传输客户端（支持可选自定义根证书 PEM 以便 TLS 自签证书联调）。
    pub fn new(
        allow_insecure_localhost: bool,
        extra_ca_pem: Option<&[u8]>,
    ) -> Result<Self, String> {
        let mut builder = BlockingHttpClient::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .no_proxy();
        if let Some(pem) = extra_ca_pem {
            let cert = reqwest::Certificate::from_pem(pem)
                .map_err(|e| format!("解析自定义 TLS CA 证书失败: {e}"))?;
            builder = builder.add_root_certificate(cert);
        }
        let client = builder
            .build()
            .map_err(|e| format!("构建 HTTP/TLS 客户端失败: {e}"))?;
        Ok(Self {
            client,
            allow_insecure_localhost,
        })
    }

    fn build_url(&self, base_url: &str, path: &str) -> Result<String, TransportError> {
        validate_relay_base_url(base_url, self.allow_insecure_localhost)
            .map_err(|e| TransportError::InvalidUrl(e.to_string()))?;
        let base = base_url.trim().trim_end_matches('/');
        Ok(format!("{base}{path}"))
    }

    fn parse_response<T: serde::de::DeserializeOwned>(
        resp: reqwest::blocking::Response,
    ) -> Result<T, TransportError> {
        let status = resp.status().as_u16();
        let bytes = resp
            .bytes()
            .map_err(|e| TransportError::Network(format!("读取响应体失败: {e}")))?;
        if (200..300).contains(&status) {
            serde_json::from_slice(&bytes).map_err(|e| TransportError::Decode {
                http_status: status,
                detail: e.to_string(),
            })
        } else {
            match serde_json::from_slice::<ApiErrorResponse>(&bytes) {
                Ok(body) => Err(TransportError::Api {
                    http_status: status,
                    body,
                }),
                Err(_) => Err(TransportError::Api {
                    http_status: status,
                    body: ApiErrorResponse::new(
                        match status {
                            401 => ErrorCode::Unauthorized,
                            403 => ErrorCode::ForbiddenScope,
                            409 => ErrorCode::ConflictPayload,
                            410 => ErrorCode::Expired,
                            413 => ErrorCode::PayloadTooLarge,
                            429 => ErrorCode::RateLimited,
                            503 => ErrorCode::ClockUntrusted,
                            507 => ErrorCode::QuotaExceeded,
                            400 => ErrorCode::InvalidRequest,
                            _ => ErrorCode::InternalError,
                        },
                        String::from_utf8_lossy(&bytes).into_owned(),
                    ),
                }),
            }
        }
    }
}

impl RelayTransport for HttpRelayTransport {
    fn post_envelope(
        &self,
        base_url: &str,
        write_token: &str,
        req: &PostEnvelopeRequest,
    ) -> Result<PostEnvelopeResponse, TransportError> {
        let url = self.build_url(base_url, PATH_POST_ENVELOPES)?;
        let resp = self
            .client
            .post(&url)
            .bearer_auth(write_token)
            .json(req)
            .send()
            .map_err(|e| TransportError::Network(e.to_string()))?;
        Self::parse_response(resp)
    }

    fn get_inbox(
        &self,
        base_url: &str,
        read_token: &str,
        query: GetInboxQuery,
    ) -> Result<GetInboxResponse, TransportError> {
        let url = self.build_url(base_url, PATH_GET_INBOX)?;
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(c) = query.cursor {
            params.push(("cursor", c.to_string()));
        }
        if let Some(l) = query.limit {
            params.push(("limit", l.to_string()));
        }
        let resp = self
            .client
            .get(&url)
            .bearer_auth(read_token)
            .query(&params)
            .send()
            .map_err(|e| TransportError::Network(e.to_string()))?;
        Self::parse_response(resp)
    }

    fn post_receipt(
        &self,
        base_url: &str,
        ack_token_bearer: &str,
        req: &PostReceiptRequest,
    ) -> Result<PostReceiptResponse, TransportError> {
        let url = self.build_url(base_url, PATH_POST_RECEIPTS)?;
        let resp = self
            .client
            .post(&url)
            .bearer_auth(ack_token_bearer)
            .json(req)
            .send()
            .map_err(|e| TransportError::Network(e.to_string()))?;
        Self::parse_response(resp)
    }

    fn get_health(&self, base_url: &str) -> Result<HealthResponse, TransportError> {
        let url = self.build_url(base_url, PATH_GET_HEALTH)?;
        let resp = self
            .client
            .get(&url)
            .send()
            .map_err(|e| TransportError::Network(e.to_string()))?;
        Self::parse_response(resp)
    }
}

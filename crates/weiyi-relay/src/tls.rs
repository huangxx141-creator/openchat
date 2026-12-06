//! 基于 rustls（ring 密码后端）的 HTTPS TLS 服务端配置加载器。

use std::io::BufReader;
use std::sync::{Arc, Once};

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;
use thiserror::Error;
use tokio_rustls::TlsAcceptor;

use crate::config::TlsConfig;

static INSTALL_PROVIDER: Once = Once::new();

/// 确保进程内仅安装一次 rustls ring CryptoProvider（避免引入 aws-lc-rs 构建依赖）。
#[allow(deprecated)]
pub fn ensure_crypto_provider() {
    INSTALL_PROVIDER.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Error)]
pub enum TlsError {
    #[error("读取 TLS 文件失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("PEM 证书链为空或格式无效")]
    EmptyCertChain,
    #[error("PEM 私钥缺失或格式不受支持")]
    MissingPrivateKey,
    #[error("构建 rustls ServerConfig 失败: {0}")]
    Rustls(#[from] rustls::Error),
}

/// 从配置构建 `TlsAcceptor`。
pub fn build_tls_acceptor(cfg: &TlsConfig) -> Result<TlsAcceptor, TlsError> {
    ensure_crypto_provider();

    let (cert_pem, key_pem) = match cfg {
        TlsConfig::Files {
            cert_path,
            key_path,
        } => (std::fs::read(cert_path)?, std::fs::read(key_path)?),
        TlsConfig::PemBytes { cert_pem, key_pem } => (cert_pem.clone(), key_pem.clone()),
    };

    let certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut BufReader::new(cert_pem.as_slice()))
            .collect::<Result<Vec<_>, _>>()?;
    if certs.is_empty() {
        return Err(TlsError::EmptyCertChain);
    }

    let key: PrivateKeyDer<'static> =
        rustls_pemfile::private_key(&mut BufReader::new(key_pem.as_slice()))?
            .ok_or(TlsError::MissingPrivateKey)?;

    let mut server_config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    server_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

    Ok(TlsAcceptor::from(Arc::new(server_config)))
}

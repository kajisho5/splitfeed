//! RTMPS 出力用の TLS 設定。
//!
//! 証明書の検証は必ず行う。検証を止める設定は用意しない。

use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};

/// 信頼する認証局の一覧から、接続用の設定を作る。
pub fn client_config(roots: RootCertStore) -> Arc<ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

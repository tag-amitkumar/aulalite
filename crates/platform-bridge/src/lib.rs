// crates/platform-bridge/src/lib.rs
use async_trait::async_trait;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("permission denied")]
    PermissionDenied,
    #[error("not implemented on this platform")]
    NotImplemented,
    #[error("io: {0}")]
    Io(String),
}

#[async_trait]
pub trait PlatformBridge: Send + Sync {
    async fn current_id_token(&self) -> Result<String, BridgeError>;
    async fn sign_in_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError>;
    async fn sign_up_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Result<String, BridgeError>;
    async fn sign_out(&self) -> Result<(), BridgeError>;
    async fn send_password_reset(&self, email: &str) -> Result<(), BridgeError>;
}

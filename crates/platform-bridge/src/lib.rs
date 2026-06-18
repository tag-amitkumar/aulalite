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

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
pub trait PlatformBridge {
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

#[cfg(target_arch = "wasm32")]
pub mod web;

#[cfg(not(target_arch = "wasm32"))]
pub mod native;

#[cfg(not(target_arch = "wasm32"))]
pub mod native_store;

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use crate::PlatformBridge;

    fn assert_platform_bridge<T: PlatformBridge>(_: T) {}

    #[test]
    fn web_bridge_implements_platform_bridge() {
        assert_platform_bridge(crate::web::WebBridge);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod native_trait_tests {
    use crate::PlatformBridge;

    fn assert_platform_bridge<T: PlatformBridge>(_: T) {}

    #[test]
    fn native_bridge_implements_platform_bridge() {
        // Also exercises the Send + Sync bounds on the non-wasm trait.
        assert_platform_bridge(crate::native::NativeBridge);
    }
}

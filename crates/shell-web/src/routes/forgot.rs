// crates/shell-web/src/routes/forgot.rs
use dioxus::prelude::*;

#[component]
pub fn Forgot() -> Element {
    rsx! {
        features_auth::ForgotPassword {}
    }
}

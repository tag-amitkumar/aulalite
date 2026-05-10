// crates/shell-web/src/routes/login.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;

use crate::route_enum::Route;

#[component]
pub fn Login() -> Element {
    let nav = use_navigator();
    rsx! {
        features_auth::Login {
            on_success: move |_token: String| {
                nav.push(Route::Dashboard {});
            },
        }
    }
}

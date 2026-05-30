// crates/shell-web/src/routes/signup.rs
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::{self, ApiContext};

use crate::contexts::{UserContext, UserContextSignal};
use crate::route_enum::Route;

#[component]
pub fn Signup() -> Element {
    let nav = use_navigator();
    let mut api_signal = use_context::<Signal<ApiContext>>();
    let mut user_signal = use_context::<UserContextSignal>();

    let on_success = move |token: String| {
        #[cfg(target_arch = "wasm32")]
        let base_url = String::new();
        #[cfg(not(target_arch = "wasm32"))]
        let base_url = api::native_api_base_url();
        api_signal.set(ApiContext {
            base_url,
            id_token: token,
        });
        let api_ctx = api_signal.read().clone();
        spawn(async move {
            if let Ok(dto) = api::get_me(&api_ctx).await {
                user_signal.set(Some(UserContext::from_dto(dto)));
            }
            nav.push(Route::Dashboard {});
        });
    };

    rsx! {
        features_auth::Signup { on_success: on_success }
    }
}

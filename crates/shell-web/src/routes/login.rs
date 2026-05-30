// crates/shell-web/src/routes/login.rs
use design_system::AulaLogo;
use dioxus::prelude::*;
use dioxus_router::use_navigator;
use features_courses::api::{self, ApiContext};

use crate::contexts::{UserContext, UserContextSignal};
use crate::route_enum::Route;

#[component]
pub fn Login() -> Element {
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
        div { class: "auth-composite motion-page",
            section { class: "auth-hero-visual",
                div { class: "auth-hero-copy",
                    AulaLogo { class: "auth-hero-logo".to_string(), compact: false }
                    p { class: "auth-hero-kicker", "Elite live learning" }
                    h2 { "A workspace built for modern academies." }
                    p { "Run courses, live rooms, assignments, and schedules with the polish students expect." }
                }
            }
            div { class: "auth-panel-stack",
                features_auth::Login { on_success: on_success }
            }
        }
    }
}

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
        div { class: "auth-composite motion-page",
            section { class: "auth-hero-visual",
                design_system::AuthHero {}
                div { class: "auth-hero-copy",
                    div { class: "auth-hero-brand",
                        // mark.svg is a dark emblem with a cream "A" — reads cleanly on the warm canvas
                        img {
                            class: "auth-hero-mark",
                            src: "/assets/brand/aulalite-mark.svg",
                            alt: "AulaLite",
                        }
                        // serif wordmark drawn in CSS — dark green with a gold "Lite" on the cream stage
                        span { class: "auth-hero-wordmark", "Aula", span { class: "gold", "Lite" } }
                    }
                    p { class: "auth-hero-kicker", "Start your academy" }
                    h2 { "Spin up a live academy in minutes." }
                    p { "Create courses, host live rooms, and bring your students into one polished workspace." }
                    div { class: "auth-hero-meta",
                        span { strong { "No setup" } " required" }
                        span { strong { "Live rooms" } " out of the box" }
                    }
                }
            }
            div { class: "auth-panel-stack",
                features_auth::Signup { on_success: on_success }
            }
        }
    }
}

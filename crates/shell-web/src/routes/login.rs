// crates/shell-web/src/routes/login.rs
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
    let dev_login_config = use_resource(move || async move {
        api::get_dev_login_config(&ApiContext {
            base_url: String::new(),
            id_token: String::new(),
        })
        .await
    });

    let on_success = move |token: String| {
        api_signal.set(ApiContext {
            base_url: String::new(),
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
        div { class: "auth-composite",
            if let Some(Ok(config)) = dev_login_config.read().as_ref() {
                if config.enabled && !config.profiles.is_empty() {
                    section { class: "auth-local-panel ds-card",
                        p { class: "auth-eyebrow", "Local testing" }
                        h2 { "Choose a test profile" }
                        div { class: "auth-account-grid",
                            for profile in &config.profiles {
                                button {
                                    key: "{profile.name}",
                                    class: "ds-button ds-button--secondary auth-account-button",
                                    onclick: {
                                        let profile_name = profile.name.clone();
                                        let dev_on_success = on_success.clone();
                                        move |_| {
                                            let profile_name = profile_name.clone();
                                            let mut dev_on_success = dev_on_success.clone();
                                            spawn(async move {
                                                let api_ctx = ApiContext {
                                                    base_url: String::new(),
                                                    id_token: String::new(),
                                                };
                                                if let Ok(response) = api::dev_login(&api_ctx, &profile_name).await {
                                                    dev_on_success(response.id_token);
                                                }
                                            });
                                        }
                                    },
                                    "{profile.display_name}"
                                }
                            }
                        }
                    }
                }
            }
            features_auth::Login { on_success: on_success }
        }
    }
}

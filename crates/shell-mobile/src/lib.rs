// Library target for mobile linking (iOS/Android produce staticlib/cdylib).

mod route_enum;

use design_system::ToastProvider;
use dioxus::prelude::*;
use dioxus_router::Router;

#[component]
pub fn MobileApp() -> Element {
    let auth = shell_web::auth_bootstrap::use_auth_bootstrap();

    rsx! {
        design_system::KineticsStyles {}
        design_system::LocaleProvider {
            design_system::kinetics_ui::ThemeProvider {
                ToastProvider {
                    if *auth.auth_ready.read() {
                        Router::<route_enum::MobileRoute> {}
                    } else {
                        shell_web::auth_bootstrap::AuthSplash {}
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_app_is_exported_from_library_target() {
        let app: fn() -> Element = MobileApp;
        let _ = app;
    }

    #[test]
    fn mobile_app_renders_auth_splash_before_bootstrap_ready() {
        let mut dom = VirtualDom::new(MobileApp);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("app-auth-splash"), "html: {html}");
        assert!(html.contains("Aula"), "html: {html}");
    }
}

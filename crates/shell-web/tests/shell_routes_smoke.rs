//! Phase 1.5: SSR smokes for the new shell-web routes.
//!
//! Each test wires up a `MemoryHistory` set to the route under test, then
//! mounts the full `Router::<Route>` so the route component runs inside
//! a real Router context (`use_navigator()` works).

use std::rc::Rc;

use design_system::ToastProvider;
use dioxus::prelude::*;
use dioxus_router::Router;
use dioxus_ssr::render;
use features_courses::api::ApiContext;
use shell_web::contexts::{UserContext, UserContextSignal};
use shell_web::route_enum::Route;

fn fake_api() -> ApiContext {
    ApiContext {
        base_url: "http://localhost:8080".into(),
        id_token: String::new(),
    }
}

fn fake_user() -> UserContext {
    UserContext {
        user_id: "00000000-0000-0000-0000-000000000001".into(),
        display_name: "Test User".into(),
        email: "test@example.test".into(),
        tenant_role: Some(core_types::TenantRole::Teacher),
        is_platform_admin: false,
    }
}

#[derive(Clone, PartialEq, Props)]
struct HarnessProps {
    path: String,
    signed_in: bool,
}

#[component]
fn Harness(props: HarnessProps) -> Element {
    // Provide a memory-backed history pinned to the requested path so the
    // Router renders the matching route component on first paint.
    use_hook(|| {
        let history = Rc::new(dioxus::history::MemoryHistory::with_initial_path(
            props.path.clone(),
        ));
        dioxus::history::provide_history_context(history);
    });

    let api_signal = use_signal(fake_api);
    let user_signal: UserContextSignal = use_signal(|| {
        if props.signed_in {
            Some(fake_user())
        } else {
            None
        }
    });
    use_context_provider::<Signal<ApiContext>>(|| api_signal);
    use_context_provider::<UserContextSignal>(|| user_signal);
    use_context_provider(|| api_signal.read().clone());

    rsx! {
        ToastProvider {
            Router::<Route> {}
        }
    }
}

fn dom_for_path(path: &str, signed_in: bool) -> VirtualDom {
    VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            path: path.to_string(),
            signed_in,
        },
    )
}

#[test]
fn login_route_renders() {
    let mut dom = dom_for_path("/login", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    // Login form should at least render the email field.
    assert!(
        html.contains("email") || html.contains("Email"),
        "html missing email field: {html}"
    );
}

#[test]
fn dashboard_route_renders_for_signed_in_user() {
    let mut dom = dom_for_path("/", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    // Dashboard has the user's display name in the AppShell header OR the
    // welcome heading. Loading state OK too.
    assert!(
        html.contains("Test User") || html.contains("Loading") || html.contains("Welcome"),
        "html missing expected content: {html}"
    );
}

#[test]
fn nav_links_do_not_point_at_unknown_dashboard_route() {
    // The router defines Dashboard at "/", not "/dashboard". If any nav
    // link ships pointing at "/dashboard", clicking it surfaces
    // "Failed to parse route".
    let mut dom = dom_for_path("/", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    assert!(
        !html.contains("href=\"/dashboard\""),
        "found nav link to /dashboard, which is not a real route. html: {html}"
    );
}

#[test]
fn course_list_route_renders_for_teacher() {
    let mut dom = dom_for_path("/courses", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    // Teacher should see SOMETHING (empty list message + course-list-page wrapper).
    assert!(html.len() > 100, "html too short: {html}");
}

#[test]
fn course_detail_outline_route_renders() {
    let mut dom = dom_for_path("/courses/math", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    assert!(html.len() > 50, "html too short: {html}");
}

#[test]
fn course_detail_people_route_renders() {
    let mut dom = dom_for_path("/courses/math/people", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    assert!(html.len() > 50, "html too short: {html}");
}

#[test]
fn course_detail_schedule_route_renders() {
    let mut dom = dom_for_path("/courses/math/schedule", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    assert!(html.len() > 50, "html too short: {html}");
}

#[test]
fn assignment_list_route_renders() {
    let mut dom = dom_for_path("/courses/math/assignments", true);
    let _ = dom.rebuild_in_place();
    let html = render(&dom);
    assert!(html.len() > 50, "html too short: {html}");
}

#[test]
fn unauthenticated_dashboard_does_not_panic() {
    let mut dom = dom_for_path("/", false);
    let _ = dom.rebuild_in_place();
    let _ = render(&dom);
    // No panic = pass. Dashboard should render the redirect placeholder or loading.
}

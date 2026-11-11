// crates/features-courses/src/leave_warning.rs
//! "Leave site?" warning for a teacher who is broadcasting a live class.
//! Leaving the page ends the broadcast, so every student loses the teacher's
//! video. While the teacher is on air the browser asks first; students (and a
//! teacher who is not live) just leave.
//!
//! Three ways out are covered:
//! - reload, closing the tab, typing an address: the browser's own
//!   "Leave site?" (`beforeunload`);
//! - links to other app pages (the menu): the app normally turns these into
//!   in-page route changes (app-bootstrap.js), which never ask. While live they
//!   load as a normal page instead, so the browser asks first;
//! - Back / Forward inside the app: the class address is put back and the
//!   target loads as a normal page, so the browser asks first too. This needs
//!   [`install_history_guard`] at start-up, before the router exists (see there).

/// Whether leaving the page right now should ask "Leave site?" first.
pub fn should_warn_before_leaving(is_teacher: bool, publishing: bool) -> bool {
    is_teacher && publishing
}

/// A click on a link, as far as deciding whether it leaves this page.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkClick {
    pub button: i16,
    /// Ctrl, Cmd, Shift or Alt held (opens elsewhere).
    pub modifier: bool,
    pub target: Option<String>,
    pub download: bool,
    pub rel: String,
    pub same_origin: bool,
    /// The raw `href` attribute.
    pub href: String,
    /// Path and query the link resolves to, and those of this page.
    pub next_page: String,
    pub current_page: String,
}

/// Whether following the link loads another page of this site in this tab
/// (the same rules app-bootstrap.js uses to route links inside the app).
pub fn link_leaves_page(click: &LinkClick) -> bool {
    let same_tab = click
        .target
        .as_deref()
        .is_none_or(|t| t.is_empty() || t == "_self");
    click.button == 0
        && !click.modifier
        && same_tab
        && !click.download
        && !click.rel.split_whitespace().any(|r| r == "external")
        && !click.href.is_empty()
        && !click.href.starts_with('#')
        && click.same_origin
        && click.next_page != click.current_page
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::{link_leaves_page, LinkClick};
    use js_sys::Reflect;
    use wasm_bindgen::{JsCast, JsValue};

    fn prop(obj: &JsValue, key: &str) -> JsValue {
        Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
    }

    /// Where a click goes, when it follows a link that leaves this page.
    pub fn leaving_link_url(event: &web_sys::Event) -> Option<String> {
        let window = web_sys::window()?;
        let element: web_sys::Element = event.target()?.dyn_into().ok()?;
        let anchor = element.closest("a").ok()??;
        let href = anchor.get_attribute("href").unwrap_or_default();
        let location = window.location();
        let here = web_sys::Url::new(&location.href().ok()?).ok()?;
        let next = web_sys::Url::new_with_base(&href, &here.href()).ok()?;
        let click = LinkClick {
            button: prop(event, "button").as_f64().unwrap_or(-1.0) as i16,
            modifier: ["metaKey", "ctrlKey", "shiftKey", "altKey"]
                .iter()
                .any(|key| prop(event, key).as_bool().unwrap_or(false)),
            target: anchor.get_attribute("target"),
            download: anchor.has_attribute("download"),
            rel: anchor.get_attribute("rel").unwrap_or_default(),
            same_origin: next.origin() == here.origin(),
            href,
            next_page: format!("{}{}", next.pathname(), next.search()),
            current_page: format!("{}{}", here.pathname(), here.search()),
        };
        link_leaves_page(&click).then(|| next.href())
    }

    /// `history.pushState(null, "", url)`.
    pub fn push_url(url: &str) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let history = prop(&window, "history");
        if let Ok(push) = prop(&history, "pushState").dyn_into::<js_sys::Function>() {
            let _ = push.call3(
                &history,
                &JsValue::NULL,
                &JsValue::from_str(""),
                &JsValue::from_str(url),
            );
        }
    }

    pub fn page_url() -> String {
        web_sys::window()
            .and_then(|w| w.location().href().ok())
            .unwrap_or_default()
    }

    /// Leave by a normal page load, so the browser asks "Leave site?" first.
    pub fn load_page(url: &str) {
        if let Some(window) = web_sys::window() {
            let _ = window.location().assign(url);
        }
    }

    /// The class page that is guarding Back / Forward right now, if any.
    pub struct HistoryGuard {
        pub active: std::rc::Rc<dyn Fn() -> bool>,
        pub class_url: String,
    }

    thread_local! {
        pub static HISTORY_GUARD: std::cell::RefCell<Option<HistoryGuard>> =
            const { std::cell::RefCell::new(None) };
    }
}

/// Installs the app-wide Back / Forward guard. Call it once at start-up,
/// before the app (and its router) starts: the browser runs a window's
/// `popstate` listeners in the order they were added, and the router leaves the
/// class page as soon as its own listener has run, so a guard added later by
/// the class page would never get a say. It does nothing unless a live class
/// page has switched it on ([`use_warn_before_leaving`]).
pub fn install_history_guard() {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::closure::Closure;
        use wasm_bindgen::JsCast;

        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
            let leave = browser::HISTORY_GUARD.with(|guard| {
                let guard = guard.borrow();
                let guard = guard.as_ref()?;
                if !(guard.active)() {
                    return None;
                }
                let target = browser::page_url();
                (target != guard.class_url).then(|| (target, guard.class_url.clone()))
            });
            if let Some((target, class_url)) = leave {
                // Keep the class on screen (the router never sees this step)
                // and go to the target by a normal page load instead.
                event.stop_immediate_propagation();
                browser::push_url(&class_url);
                browser::load_page(&target);
            }
        });
        if let Some(window) = web_sys::window() {
            let _ = window
                .add_event_listener_with_callback("popstate", listener.as_ref().unchecked_ref());
        }
        // Lives as long as the page.
        listener.forget();
    }
}

/// While `active()` is true, leaving this page asks "Leave site?" first (see
/// the module notes). Everything is undone when the component unmounts.
pub fn use_warn_before_leaving(active: impl Fn() -> bool + 'static) {
    #[cfg(target_arch = "wasm32")]
    {
        use dioxus::prelude::{use_drop, use_hook};
        use std::rc::Rc;
        use wasm_bindgen::closure::Closure;
        use wasm_bindgen::JsCast;

        type Listener = Closure<dyn FnMut(web_sys::Event)>;
        struct Listeners {
            before_unload: Listener,
            link_click: Listener,
        }

        let listeners = use_hook(move || {
            let active = Rc::new(active);
            let before_unload = {
                let active = active.clone();
                Listener::new(move |event: web_sys::Event| {
                    if active() {
                        // preventDefault() prompts in current browsers; a set
                        // returnValue does it in older ones.
                        event.prevent_default();
                        let _ = js_sys::Reflect::set(
                            &event,
                            &wasm_bindgen::JsValue::from_str("returnValue"),
                            &wasm_bindgen::JsValue::from_str(""),
                        );
                    }
                })
            };
            let link_click = {
                let active = active.clone();
                Listener::new(move |event: web_sys::Event| {
                    if !active() {
                        return;
                    }
                    if let Some(url) = browser::leaving_link_url(&event) {
                        event.prevent_default();
                        event.stop_immediate_propagation();
                        browser::load_page(&url);
                    }
                })
            };
            browser::HISTORY_GUARD.with(|guard| {
                *guard.borrow_mut() = Some(browser::HistoryGuard {
                    active: active.clone(),
                    class_url: browser::page_url(),
                });
            });
            if let Some(window) = web_sys::window() {
                let _ = window.add_event_listener_with_callback(
                    "beforeunload",
                    before_unload.as_ref().unchecked_ref(),
                );
                // Capture phase on window: runs before app-bootstrap.js (a
                // document listener) turns the click into a route change.
                let _ = window.add_event_listener_with_callback_and_bool(
                    "click",
                    link_click.as_ref().unchecked_ref(),
                    true,
                );
            }
            Rc::new(Listeners {
                before_unload,
                link_click,
            })
        });
        use_drop(move || {
            if let Some(window) = web_sys::window() {
                let _ = window.remove_event_listener_with_callback(
                    "beforeunload",
                    listeners.before_unload.as_ref().unchecked_ref(),
                );
                let _ = window.remove_event_listener_with_callback_and_bool(
                    "click",
                    listeners.link_click.as_ref().unchecked_ref(),
                    true,
                );
            }
            browser::HISTORY_GUARD.with(|guard| *guard.borrow_mut() = None);
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(href: &str, next_page: &str) -> LinkClick {
        LinkClick {
            button: 0,
            modifier: false,
            target: None,
            download: false,
            rel: String::new(),
            same_origin: true,
            href: href.to_string(),
            next_page: next_page.to_string(),
            current_page: "/courses/physics/sessions/42".to_string(),
        }
    }

    #[test]
    fn a_plain_click_to_another_app_page_leaves_the_class() {
        assert!(link_leaves_page(&click("/", "/")));
        assert!(link_leaves_page(&click("/courses", "/courses")));
        assert!(link_leaves_page(&click("/search?q=x", "/search?q=x")));
    }

    #[test]
    fn clicks_that_stay_on_the_class_page_are_left_alone() {
        // Same page, or only the #fragment changes.
        let current = "/courses/physics/sessions/42";
        assert!(!link_leaves_page(&click(current, current)));
        assert!(!link_leaves_page(&click("#chat", current)));
        // New tab / window, download, external link, other site.
        let mut c = click("/", "/");
        c.target = Some("_blank".into());
        assert!(!link_leaves_page(&c));
        let mut c = click("/", "/");
        c.target = Some("_self".into());
        assert!(link_leaves_page(&c));
        let mut c = click("/files/notes.pdf", "/files/notes.pdf");
        c.download = true;
        assert!(!link_leaves_page(&c));
        let mut c = click("/", "/");
        c.rel = "noopener external".into();
        assert!(!link_leaves_page(&c));
        let mut c = click("https://example.com/", "/");
        c.same_origin = false;
        assert!(!link_leaves_page(&c));
        // Ctrl/Cmd/Shift/Alt-click or a non-left button opens elsewhere.
        let mut c = click("/", "/");
        c.modifier = true;
        assert!(!link_leaves_page(&c));
        let mut c = click("/", "/");
        c.button = 1;
        assert!(!link_leaves_page(&c));
        assert!(!link_leaves_page(&click("", "/")));
    }

    #[test]
    fn warns_only_a_teacher_who_is_broadcasting() {
        assert!(should_warn_before_leaving(true, true));
        // A teacher who has not gone live (or already ended) can just leave.
        assert!(!should_warn_before_leaving(true, false));
        // Students never get the warning.
        assert!(!should_warn_before_leaving(false, true));
        assert!(!should_warn_before_leaving(false, false));
    }
}

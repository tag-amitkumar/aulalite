// crates/features-courses/src/a11y.rs
//! Accessibility primitives shared across the app:
//!
//! * [`SkipToContent`] — a "skip to main content" link that is the first
//!   focusable element on the page. It stays visually hidden until focused
//!   (keyboard / screen-reader users), then animates into view. Activating it
//!   jumps focus past the navigation chrome straight to the main content
//!   region. Mount it once, as the very first child of the app root, and give
//!   the main content container `id="main-content"` (or pass a custom
//!   `target_id`).
//!
//! Dialog Tab containment deliberately does NOT live here. The design-system
//! `Modal`, `Sheet`, and command-palette overlays each own their trap next to
//! the `role="dialog"` / `aria-modal` / Escape-to-close wiring they already
//! have (`design_system::modal::trap_modal_focus` and its siblings), so a
//! second, generic trap in this module would only be a dead parallel
//! implementation.

use dioxus::prelude::*;

/// Default DOM id the [`SkipToContent`] link targets. The app's main content
/// region should carry this id (or you can override via `target_id`).
pub const MAIN_CONTENT_ID: &str = "main-content";

#[derive(Props, Clone, PartialEq)]
pub struct SkipToContentProps {
    /// The id of the main-content landmark to jump to. Defaults to
    /// [`MAIN_CONTENT_ID`].
    #[props(default = MAIN_CONTENT_ID.to_string())]
    pub target_id: String,
    /// Visible link text. Defaults to "Skip to main content".
    #[props(default = "Skip to main content".to_string())]
    pub label: String,
}

/// A WCAG 2.4.1 "bypass blocks" skip link.
///
/// Renders an `<a href="#{target_id}">` that is the first focusable element in
/// the tab order. It is visually hidden (off-screen) until it receives focus,
/// at which point `.skip-to-content` (see components.css) reveals it. Clicking
/// / pressing Enter navigates to the in-page anchor.
///
/// For focus (not just scroll) to follow the jump, give the target landmark
/// `tabindex="-1"` (e.g. `<section id="main-content" tabindex="-1">`). Evergreen
/// browsers then move keyboard focus onto the target on hash navigation, so the
/// next Tab continues from the main content rather than the top of the page.
/// This keeps the component dependency-free (no raw DOM access required).
#[component]
pub fn SkipToContent(props: SkipToContentProps) -> Element {
    let href = format!("#{}", props.target_id);
    rsx! {
        a {
            class: "skip-to-content",
            href: "{href}",
            "{props.label}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_link_renders_anchor_to_default_target() {
        fn app() -> Element {
            rsx! { SkipToContent {} }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("class=\"skip-to-content\""),
            "skip link class missing: {html}"
        );
        assert!(
            html.contains("href=\"#main-content\""),
            "skip link should target #main-content: {html}"
        );
        assert!(
            html.contains("Skip to main content"),
            "skip link label missing: {html}"
        );
    }

    #[test]
    fn skip_link_honors_custom_target_and_label() {
        fn app() -> Element {
            rsx! {
                SkipToContent {
                    target_id: "app-content".to_string(),
                    label: "Jump to content".to_string(),
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("href=\"#app-content\""),
            "custom target missing: {html}"
        );
        assert!(
            html.contains("Jump to content"),
            "custom label missing: {html}"
        );
    }
}

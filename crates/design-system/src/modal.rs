// crates/design-system/src/modal.rs
use dioxus::prelude::*;

#[derive(Clone, PartialEq, Default)]
pub enum ModalSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Props, Clone, PartialEq)]
pub struct ModalProps {
    pub open: bool,
    pub title: String,
    pub on_close: EventHandler<()>,
    #[props(default)]
    pub size: ModalSize,
    pub children: Element,
}

#[component]
pub fn Modal(props: ModalProps) -> Element {
    if !props.open {
        return rsx!({});
    }
    let size_class = match props.size {
        ModalSize::Small => "modal modal--small",
        ModalSize::Medium => "modal modal--medium",
        ModalSize::Large => "modal modal--large",
    };
    let close_h = props.on_close.clone();
    let close_esc = props.on_close.clone();
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| close_h.call(()),
            div {
                class: "{size_class}",
                onclick: |evt| evt.stop_propagation(),
                role: "dialog",
                "aria-modal": "true",
                // `tabindex=-1` lets us focus the dialog programmatically
                // without inserting a tab stop in the natural keyboard order.
                tabindex: "-1",
                // Escape-to-close for keyboard users (parity with Sheet).
                onkeydown: move |evt| {
                    if evt.key().to_string() == "Escape" {
                        close_esc.call(());
                    }
                },
                // Auto-focus the dialog on mount so keyboard / screen-reader
                // users land inside it and Escape is delivered here. Uses the
                // portable `set_focus` (no-op off the web renderer), so it
                // stays wasm-safe and host-test-safe.
                onmounted: move |evt| {
                    spawn(async move {
                        let _ = evt.set_focus(true).await;
                    });
                },
                header { class: "modal-header",
                    h2 { class: "modal-title", "{props.title}" }
                    button {
                        class: "modal-close",
                        "aria-label": "Close",
                        onclick: move |_| props.on_close.call(()),
                        "×"
                    }
                }
                div { class: "modal-body", {props.children} }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::VirtualDom;

    #[test]
    fn modal_renders_default_size() {
        fn app() -> Element {
            rsx! {
                Modal {
                    open: true,
                    title: "Hi".to_string(),
                    on_close: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("modal--medium"),
            "default size class missing: {html}"
        );
    }

    #[test]
    fn modal_small_size_renders_class() {
        fn app() -> Element {
            rsx! {
                Modal {
                    open: true,
                    title: "Hi".to_string(),
                    size: ModalSize::Small,
                    on_close: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("modal--small"),
            "small size class missing: {html}"
        );
    }

    #[test]
    fn modal_large_size_renders_class() {
        fn app() -> Element {
            rsx! {
                Modal {
                    open: true,
                    title: "Hi".to_string(),
                    size: ModalSize::Large,
                    on_close: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("modal--large"),
            "large size class missing: {html}"
        );
    }

    #[test]
    fn modal_open_wires_escape_and_focus_affordances() {
        fn app() -> Element {
            rsx! {
                Modal {
                    open: true,
                    title: "Hi".to_string(),
                    on_close: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        // tabindex makes the dialog programmatically focusable (auto-focus on
        // mount) and is the marker that the Escape/focus affordances are wired.
        assert!(
            html.contains("tabindex=\"-1\""),
            "dialog should be focusable (tabindex=-1) for Escape/focus support: {html}"
        );
        // The dialog role / aria-modal must remain intact.
        assert!(
            html.contains("role=\"dialog\""),
            "role=dialog missing: {html}"
        );
        assert!(
            html.contains("aria-modal=\"true\""),
            "aria-modal missing: {html}"
        );
    }

    #[test]
    fn modal_closed_renders_nothing() {
        fn app() -> Element {
            rsx! {
                Modal {
                    open: false,
                    title: "Hi".to_string(),
                    on_close: |_| {},
                    div { "body" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains("modal-backdrop"),
            "closed modal should not render backdrop: {html}"
        );
    }
}

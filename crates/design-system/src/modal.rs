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
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| close_h.call(()),
            div {
                class: "{size_class}",
                onclick: |evt| evt.stop_propagation(),
                role: "dialog",
                "aria-modal": "true",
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

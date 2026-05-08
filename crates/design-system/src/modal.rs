// crates/design-system/src/modal.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct ModalProps {
    pub open: bool,
    pub title: String,
    pub on_close: EventHandler<()>,
    pub children: Element,
}

#[component]
pub fn Modal(props: ModalProps) -> Element {
    if !props.open {
        return rsx!({});
    }
    let close_h = props.on_close.clone();
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| close_h.call(()),
            div {
                class: "modal",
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

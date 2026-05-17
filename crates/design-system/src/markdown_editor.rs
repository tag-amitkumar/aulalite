// crates/design-system/src/markdown_editor.rs
use dioxus::prelude::*;
use pulldown_cmark::{html, Parser};

#[derive(Props, Clone, PartialEq)]
pub struct MarkdownEditorProps {
    pub value: String,
    pub on_change: EventHandler<String>,
    #[props(default = false)]
    pub disabled: bool,
}

#[derive(Clone, PartialEq)]
enum Mode {
    Edit,
    Preview,
}

#[component]
pub fn MarkdownEditor(props: MarkdownEditorProps) -> Element {
    let mut mode = use_signal(|| Mode::Edit);
    let on_change = props.on_change.clone();

    let preview_html = {
        let parser = Parser::new(&props.value);
        let mut out = String::new();
        html::push_html(&mut out, parser);
        out
    };

    rsx! {
        div { class: "ds-md-editor",
            div { class: "ds-md-tabs",
                button {
                    class: if matches!(*mode.read(), Mode::Edit) { "ds-tab ds-tab--active" } else { "ds-tab" },
                    onclick: move |_| mode.set(Mode::Edit),
                    "Edit"
                }
                button {
                    class: if matches!(*mode.read(), Mode::Preview) { "ds-tab ds-tab--active" } else { "ds-tab" },
                    onclick: move |_| mode.set(Mode::Preview),
                    "Preview"
                }
            }
            match *mode.read() {
                Mode::Edit => rsx! {
                    textarea {
                        class: "ds-md-textarea",
                        value: "{props.value}",
                        disabled: props.disabled,
                        oninput: move |evt| on_change.call(evt.value()),
                    }
                },
                Mode::Preview => rsx! {
                    div { class: "ds-md-preview", dangerous_inner_html: "{preview_html}" }
                },
            }
        }
    }
}

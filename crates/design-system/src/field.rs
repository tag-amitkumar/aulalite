use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct FieldProps {
    pub children: Element,
    pub label: String,
    #[props(default)]
    pub helper: Option<String>,
    #[props(default)]
    pub error: Option<String>,
    /// HTML id of the wrapped input — used by the <label> for accessibility.
    #[props(default)]
    pub for_id: Option<String>,
    /// When true, the helper/error region renders even if empty (preserves vertical rhythm).
    #[props(default)]
    pub reserve_helper_space: bool,
}

#[component]
pub fn Field(props: FieldProps) -> Element {
    let helper_or_error = props.error.clone().or_else(|| props.helper.clone());
    let show_error = props.error.is_some();
    let helper_class = if show_error {
        "ds-field-helper ds-field-helper--error"
    } else {
        "ds-field-helper"
    };

    rsx! {
        div { class: "ds-field",
            label {
                class: "ds-field-label",
                r#for: props.for_id.clone().unwrap_or_default(),
                "{props.label}"
            }
            {props.children}
            if let Some(text) = &helper_or_error {
                p { class: "{helper_class}", "{text}" }
            } else if props.reserve_helper_space {
                p { class: "ds-field-helper", "" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_renders_label_and_helper() {
        fn app() -> Element {
            rsx! {
                Field {
                    label: "Email".to_string(),
                    helper: "We'll never share your email".to_string(),
                    input { r#type: "email", value: "" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Email"));
        // dioxus_ssr escapes apostrophes as &#39;, so check the surrounding text.
        assert!(html.contains("never share your email"));
        assert!(html.contains("ds-field-label"));
        assert!(html.contains("ds-field-helper"));
    }

    #[test]
    fn field_renders_error_overrides_helper() {
        fn app() -> Element {
            rsx! {
                Field {
                    label: "Email".to_string(),
                    helper: "We'll never share your email".to_string(),
                    error: "Email is required".to_string(),
                    input { r#type: "email", value: "" }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Email is required"));
        assert!(html.contains("ds-field-helper--error"));
        // Helper text is suppressed when an error is present.
        assert!(!html.contains("never share your email"));
    }
}

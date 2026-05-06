use dioxus::prelude::*;

#[component]
pub fn Spinner() -> Element {
    rsx! {
        div { class: "ds-spinner", role: "status", aria_label: "Loading" }
    }
}

#[cfg(test)]
mod tests {
    use super::Spinner;
    use dioxus::prelude::*;

    #[test]
    fn renders_with_role_status() {
        fn app() -> Element {
            rsx! { Spinner {} }
        }

        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);

        assert!(html.contains("role=\"status\""));
    }
}

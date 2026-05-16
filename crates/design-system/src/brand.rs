use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct AulaLogoProps {
    #[props(default = "aula-logo".to_string())]
    pub class: String,
    #[props(default = false)]
    pub compact: bool,
}

#[component]
pub fn AulaLogo(props: AulaLogoProps) -> Element {
    let src = if props.compact {
        "/assets/brand/aulalite-mark.svg"
    } else {
        "/assets/brand/aulalite-wordmark.svg"
    };
    let alt = if props.compact {
        "AulaLite"
    } else {
        "AulaLite Live Learning Academy"
    };

    rsx! {
        span { class: "{props.class}",
            img { class: "aula-logo__image", src, alt }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_renders_wordmark_by_default() {
        fn app() -> Element {
            rsx! { AulaLogo {} }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("aulalite-wordmark.svg"), "got: {html}");
        assert!(
            html.contains("AulaLite Live Learning Academy"),
            "got: {html}"
        );
    }

    #[test]
    fn logo_renders_compact_mark() {
        fn app() -> Element {
            rsx! { AulaLogo { compact: true } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("aulalite-mark.svg"), "got: {html}");
    }
}

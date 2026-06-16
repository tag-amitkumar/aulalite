use dioxus::prelude::*;

#[derive(Clone, PartialEq, Default)]
pub enum SheetSide {
    #[default]
    Right,
    Left,
    Top,
    Bottom,
}

/// Side drawer (Sheet) primitive.
///
/// The caller owns:
/// - **Toggle**: attach a click handler to the trigger that flips `open`.
///
/// The Sheet itself handles backdrop-click, Escape close, and auto-focuses
/// the panel on open so screen-reader users and keyboard-only users are
/// inside the dialog from the first tick.
///
/// **Tab containment** is best-effort: the panel has `tabindex=-1` so
/// programmatic focus works, but cycling Tab/Shift+Tab back to the start of
/// the dialog requires JS that walks the panel's focusable descendants.
/// Add a focus-trap layer (e.g. via the `focus-trap` crate or a small
/// wasm-bindgen helper) if your dialog has many interactive controls.
#[derive(Props, Clone, PartialEq)]
pub struct SheetProps {
    pub open: Signal<bool>,
    pub children: Element,
    #[props(default)]
    pub side: SheetSide,
    /// Width in pixels for left/right sheets (default 440). Ignored for top/bottom.
    #[props(default = 440)]
    pub width: u32,
    /// Height in pixels for top/bottom sheets (default 320). Ignored for left/right.
    #[props(default = 320)]
    pub height: u32,
}

#[component]
pub fn Sheet(props: SheetProps) -> Element {
    let is_open = *props.open.read();
    if !is_open {
        return rsx! {};
    }
    let side_class = match props.side {
        SheetSide::Right => "ds-sheet--right",
        SheetSide::Left => "ds-sheet--left",
        SheetSide::Top => "ds-sheet--top",
        SheetSide::Bottom => "ds-sheet--bottom",
    };
    let inline_style = match props.side {
        SheetSide::Right | SheetSide::Left => format!("width: {}px;", props.width),
        SheetSide::Top | SheetSide::Bottom => format!("height: {}px;", props.height),
    };
    let mut open_signal = props.open;
    rsx! {
        div { class: "ds-sheet-backdrop",
            "data-state": "open",
            onclick: move |_| { open_signal.set(false); },
            // Panel; clicks inside should NOT close.
            div {
                role: "dialog",
                "aria-modal": "true",
                class: "ds-sheet {side_class}",
                style: "{inline_style}",
                "data-state": "open",
                onclick: move |evt| { evt.stop_propagation(); },
                onkeydown: move |evt| {
                    if evt.key().to_string() == "Escape" {
                        open_signal.set(false);
                    }
                },
                // Auto-focus the panel on mount so the dialog receives
                // keyboard events immediately. `tabindex=-1` lets us focus
                // it programmatically without inserting a tab stop in the
                // natural keyboard order.
                onmounted: move |evt| {
                    spawn(async move {
                        let _ = evt.set_focus(true).await;
                    });
                },
                tabindex: "-1",
                {props.children}
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct SheetSlotProps {
    pub children: Element,
}

#[component]
pub fn SheetHeader(props: SheetSlotProps) -> Element {
    rsx! { div { class: "ds-sheet-header", {props.children} } }
}
#[component]
pub fn SheetTitle(props: SheetSlotProps) -> Element {
    rsx! { h2 { class: "ds-sheet-title", {props.children} } }
}
#[component]
pub fn SheetDescription(props: SheetSlotProps) -> Element {
    rsx! { p { class: "ds-sheet-description", {props.children} } }
}
#[component]
pub fn SheetBody(props: SheetSlotProps) -> Element {
    rsx! { div { class: "ds-sheet-body", {props.children} } }
}
#[component]
pub fn SheetFooter(props: SheetSlotProps) -> Element {
    rsx! { div { class: "ds-sheet-footer", {props.children} } }
}

#[derive(Props, Clone, PartialEq)]
pub struct SheetCloseProps {
    pub open: Signal<bool>,
    #[props(default = "Close".to_string())]
    pub label: String,
}

#[component]
pub fn SheetClose(props: SheetCloseProps) -> Element {
    let mut open = props.open;
    rsx! {
        button {
            r#type: "button",
            class: "ds-sheet-close",
            "aria-label": "{props.label}",
            onclick: move |_| { open.set(false); },
            "\u{00d7}"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_renders_nothing_when_closed() {
        fn app() -> Element {
            let open = use_signal(|| false);
            rsx! { Sheet { open, "body" } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains("ds-sheet-backdrop"),
            "should not render when closed: {html}"
        );
    }

    #[test]
    fn sheet_renders_panel_when_open() {
        fn app() -> Element {
            let open = use_signal(|| true);
            rsx! { Sheet { open, SheetHeader { SheetTitle { "Edit" } } } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-sheet-backdrop"));
        assert!(
            html.contains("ds-sheet--right"),
            "default side missing: {html}"
        );
        assert!(html.contains("ds-sheet-title"));
        assert!(html.contains("aria-modal=\"true\""));
    }

    #[test]
    fn sheet_left_side_class() {
        fn app() -> Element {
            let open = use_signal(|| true);
            rsx! { Sheet { open, side: SheetSide::Left, "body" } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("ds-sheet--left"),
            "left class missing: {html}"
        );
    }
}

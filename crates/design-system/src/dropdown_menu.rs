// crates/design-system/src/dropdown_menu.rs
use dioxus::prelude::*;

/// Where the content aligns relative to the trigger.
#[derive(Clone, PartialEq, Default)]
pub enum DropdownAlign {
    #[default]
    Start, // left edge of content aligns with left edge of trigger
    End,   // right edge aligns
}

/// Composition-style dropdown menu.
///
/// The caller owns:
/// - **Toggle**: attach a click handler to the trigger that flips `open`.
/// - **Outside-click dismissal**: detect clicks outside the dropdown and set `open` to false.
/// - **Escape-to-close**: handle the Escape key at the consumer level if desired.
/// - **Focus management**: focus return / arrow-key navigation between items.
///
/// v1 intentionally renders content only while `*open.read() == true` and has no
/// internal focus trap or keyboard navigation between items.
#[derive(Props, Clone, PartialEq)]
pub struct DropdownMenuProps {
    /// Open state. Caller owns it (e.g. `let open = use_signal(|| false);`).
    pub open: Signal<bool>,
    /// Trigger element (button, etc.). Click handler is attached by caller.
    pub trigger: Element,
    /// Menu content (typically <DropdownMenuItem ...>).
    pub children: Element,
    #[props(default)]
    pub align: DropdownAlign,
}

#[component]
pub fn DropdownMenu(props: DropdownMenuProps) -> Element {
    let is_open = *props.open.read();
    let align_class = match props.align {
        DropdownAlign::Start => "ds-dropdown-content--start",
        DropdownAlign::End => "ds-dropdown-content--end",
    };
    let state = if is_open { "open" } else { "closed" };
    rsx! {
        div { class: "ds-dropdown",
            {props.trigger}
            if is_open {
                div {
                    role: "menu",
                    class: "ds-dropdown-content {align_class}",
                    "data-state": "{state}",
                    {props.children}
                }
            }
        }
    }
}

#[derive(Clone, PartialEq, Default)]
pub enum DropdownItemTone {
    #[default]
    Default,
    Danger,
}

#[derive(Props, Clone, PartialEq)]
pub struct DropdownMenuItemProps {
    pub label: String,
    pub on_select: EventHandler<MouseEvent>,
    #[props(default)]
    pub tone: DropdownItemTone,
    #[props(default)]
    pub disabled: bool,
    /// Optional icon glyph (rendered before the label).
    #[props(default)]
    pub leading_icon: Option<Element>,
}

#[component]
pub fn DropdownMenuItem(props: DropdownMenuItemProps) -> Element {
    let tone_class = match props.tone {
        DropdownItemTone::Default => "",
        DropdownItemTone::Danger => " ds-dropdown-item--danger",
    };
    let class = format!("ds-dropdown-item{tone_class}");
    rsx! {
        button {
            role: "menuitem",
            r#type: "button",
            class: "{class}",
            disabled: props.disabled,
            onclick: move |evt| props.on_select.call(evt),
            if let Some(icon) = &props.leading_icon {
                span { class: "ds-dropdown-item-icon", {icon.clone()} }
            }
            "{props.label}"
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct DropdownMenuLabelProps { pub children: Element }
#[component]
pub fn DropdownMenuLabel(props: DropdownMenuLabelProps) -> Element {
    rsx! { div { class: "ds-dropdown-label", role: "presentation", {props.children} } }
}

#[component]
pub fn DropdownMenuSeparator() -> Element {
    rsx! { hr { class: "ds-dropdown-separator", role: "separator" } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropdown_hidden_when_closed() {
        fn app() -> Element {
            let open = use_signal(|| false);
            rsx! {
                DropdownMenu {
                    open,
                    trigger: rsx! { button { "x" } },
                    DropdownMenuItem { label: "a".to_string(), on_select: |_| {} }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(!html.contains("ds-dropdown-content"), "content should not render when closed: {html}");
    }

    #[test]
    fn dropdown_renders_content_when_open() {
        fn app() -> Element {
            let open = use_signal(|| true);
            rsx! {
                DropdownMenu {
                    open,
                    trigger: rsx! { button { "x" } },
                    DropdownMenuItem { label: "Sign out".to_string(), on_select: |_| {} }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-dropdown-content"), "content missing: {html}");
        assert!(html.contains("Sign out"));
        assert!(html.contains("data-state=\"open\""));
    }

    #[test]
    fn dropdown_align_end_class() {
        fn app() -> Element {
            let open = use_signal(|| true);
            rsx! {
                DropdownMenu {
                    open,
                    align: DropdownAlign::End,
                    trigger: rsx! { button { "x" } },
                    DropdownMenuItem { label: "a".to_string(), on_select: |_| {} }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-dropdown-content--end"), "end alignment missing: {html}");
    }

    #[test]
    fn dropdown_item_danger_tone_class() {
        fn app() -> Element {
            let open = use_signal(|| true);
            rsx! {
                DropdownMenu {
                    open,
                    trigger: rsx! { button { "x" } },
                    DropdownMenuItem { label: "Delete".to_string(), tone: DropdownItemTone::Danger, on_select: |_| {} }
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ds-dropdown-item--danger"), "danger class missing: {html}");
    }
}

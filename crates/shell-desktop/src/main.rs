use dioxus::prelude::*;

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    rsx! {
        div { class: "app-shell",
            h1 { "AulaLite (Desktop)" }
            p { "Phase 0 — hello world" }
        }
    }
}

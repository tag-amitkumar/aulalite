// crates/shell-web/src/main.rs
fn main() {
    // Before the router exists, so a live class can stop Back / Forward first.
    features_courses::leave_warning::install_history_guard();
    dioxus::launch(shell_web::App);
}

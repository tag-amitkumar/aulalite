use std::fs;
use std::path::PathBuf;

fn shell_asset(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("public")
        .join("assets")
        .join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn design_asset(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("design-system")
        .join("assets")
        .join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

#[test]
fn shell_and_design_system_assets_stay_in_sync() {
    assert_eq!(shell_asset("tokens.css"), design_asset("tokens.css"));
    assert_eq!(
        shell_asset("components.css"),
        design_asset("components.css")
    );
}

#[test]
fn tokens_define_modern_academy_theme_contract() {
    let css = shell_asset("tokens.css");

    for expected in [
        "--color-paper",
        "--color-ink",
        "--color-accent",
        "--color-accent-strong",
        "--color-live",
        "--font-display",
        "--font-body",
        "--radius-md: 8px",
    ] {
        assert!(
            css.contains(expected),
            "tokens.css missing expected token `{expected}`"
        );
    }
}

#[test]
fn components_cover_editorial_web_surface() {
    let css = shell_asset("components.css");

    for selector in [
        ".auth-composite",
        ".auth-local-panel",
        ".auth-title",
        ".app-shell-layout",
        ".app-side",
        ".app-topbar",
        ".page-header",
        ".dashboard-grid",
        ".dashboard-stat",
        ".course-cards",
        ".course-card-cover-empty",
        ".course-detail-header",
        ".schedule-list",
        ".live-room-view",
        ".live-room-broadcast",
        ".live-room-sidebars",
    ] {
        assert!(
            css.contains(selector),
            "components.css missing expected selector `{selector}`"
        );
    }
}

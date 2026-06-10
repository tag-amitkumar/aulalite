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

fn shell_asset_bytes(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("public")
        .join("assets")
        .join(name);
    fs::read(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn design_asset_bytes(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("design-system")
        .join("assets")
        .join(name);
    fs::read(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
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

    for expected in [
        "--color-paper",
        "--color-ink",
        "--color-accent",
        "--color-gold",
        "--color-oxblood",
        "--motion-fast",
        "--motion-page",
        "--font-display",
        "--font-body",
        "--radius-md: 8px",
    ] {
        assert!(
            css.contains(expected),
            "tokens.css missing expected token `{expected}`"
        );
    }

    for expected in [
        "--ease-snappy",
        "--ease-decelerate",
        "--ease-accelerate",
        "--ease-spring",
        "--ease-page-in",
        "--duration-fast",
        "--duration-medium",
        "--duration-slow",
        "--duration-page-in",
    ] {
        assert!(
            css.contains(expected),
            "tokens.css missing expected token `{expected}`"
        );
    }

    for expected in [
        // Type scale
        "--text-xs",
        "--text-sm",
        "--text-base",
        "--text-md",
        "--text-lg",
        "--text-xl",
        "--text-2xl",
        "--text-3xl",
        "--text-4xl",
        "--text-5xl",
        "--text-6xl",
        "--text-7xl",
        // Leading scale
        "--leading-xs",
        "--leading-sm",
        "--leading-base",
        "--leading-md",
        "--leading-lg",
        "--leading-xl",
        "--leading-2xl",
        "--leading-3xl",
        "--leading-4xl",
        "--leading-5xl",
        "--leading-6xl",
        "--leading-7xl",
        // Spacing extensions
        "--space-0",
        "--space-10",
        "--space-12",
        // Radius scale
        "--radius-xs",
        "--radius-lg",
        "--radius-xl",
        "--radius-2xl",
        "--radius-full",
        // Shadow elevation scale
        "--shadow-xs",
        "--shadow-xl",
        "--shadow-2xl",
    ] {
        assert!(
            css.contains(expected),
            "tokens.css missing expected token `{expected}`"
        );
    }

    for expected in [
        "--color-ink-sidebar",
        "--color-ink-stage",
        "--color-ink-stage-deep",
        "--color-on-ink-strong",
        "--color-on-ink-subtle",
        "--color-banner-warm",
        "--color-banner-warm-border",
        "--color-state-error-bg",
        "--color-state-error-border",
    ] {
        assert!(
            css.contains(expected),
            "tokens.css missing expected token `{expected}`"
        );
    }

    // Font-family tokens lead with the self-hosted faces.
    assert!(
        css.contains("\"Source Serif 4\""),
        "tokens.css must reference Source Serif 4 in --font-display"
    );
    assert!(
        css.contains("\"Inter\""),
        "tokens.css must reference Inter in --font-body"
    );

    // Dark theme keyed on the kinetics ThemeProvider attribute, with token
    // overrides only (semantic aliases flip; chromatic ramps stay invariant).
    assert!(
        css.contains("[data-ui-theme=\"dark\"]"),
        "tokens.css must define the [data-ui-theme=\"dark\"] theme block"
    );
    assert!(
        css.contains("color-scheme: dark"),
        "dark theme must opt native widgets into dark rendering"
    );
}

#[test]
fn brand_chromatic_ramps_are_complete() {
    let css = shell_asset("tokens.css");
    for color in ["green", "gold", "navy", "oxblood"] {
        for step in [
            "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
        ] {
            let expected = format!("--color-{color}-{step}");
            assert!(
                css.contains(&expected),
                "tokens.css missing expected ramp step `{expected}`"
            );
        }
    }
}

#[test]
fn semantic_and_neutral_ramps_are_complete() {
    let css = shell_asset("tokens.css");
    for color in ["info", "success", "warning", "danger", "neutral"] {
        for step in [
            "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
        ] {
            let expected = format!("--color-{color}-{step}");
            assert!(
                css.contains(&expected),
                "tokens.css missing expected ramp step `{expected}`"
            );
        }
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

    for selector in [
        ".aula-logo",
        ".ui-icon",
        ".auth-hero-visual",
        ".system-state",
        ".skeleton-line",
        ".motion-page",
        ".dashboard-hero",
        ".course-card-art",
        ".assignment-shell",
        ".live-room-stage",
    ] {
        assert!(
            css.contains(selector),
            "components.css missing expected selector `{selector}`"
        );
    }
}

#[test]
fn brand_assets_exist_and_stay_in_sync() {
    for asset in [
        "brand/aulalite-mark.svg",
        "brand/aulalite-wordmark.svg",
        "brand/academy-hero.png",
        "brand/course-cover-academy.png",
    ] {
        let shell = shell_asset_bytes(asset);
        let design = design_asset_bytes(asset);
        assert!(shell.len() > 100, "asset too small: {asset}");
        assert_eq!(shell, design, "asset not mirrored: {asset}");
    }
}

#[test]
fn fonts_exist_and_stay_in_sync() {
    for asset in [
        "fonts/SourceSerif4-Variable.woff2",
        "fonts/SourceSerif4-Italic-Variable.woff2",
        "fonts/Inter-Variable.woff2",
        "fonts/Inter-Italic-Variable.woff2",
        "fonts/LICENSE.md",
    ] {
        let shell = shell_asset_bytes(asset);
        let design = design_asset_bytes(asset);
        assert!(shell.len() > 100, "font asset too small: {asset}");
        assert_eq!(shell, design, "font asset not mirrored: {asset}");
    }
}

#[test]
fn index_references_brand_metadata() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("index.html");
    let html = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    assert!(html.contains("AulaLite"));
    assert!(html.contains("/assets/brand/aulalite-mark.svg"));
    assert!(html.contains("theme-color"));
}

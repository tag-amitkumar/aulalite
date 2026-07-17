use std::{fs, path::PathBuf};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("shell-web must be inside crates/")
        .to_path_buf()
}

#[test]
fn dioxus_framework_and_release_cli_stay_in_lockstep() {
    let root = workspace_root();
    let cargo = fs::read_to_string(root.join("Cargo.toml")).expect("workspace Cargo.toml");
    let workflow = fs::read_to_string(root.join(".github/workflows/release-candidate.yml"))
        .expect("ordered release workflow");

    assert!(cargo.contains("dioxus = \"=0.7.9\""));
    assert!(cargo.contains("dioxus-router = \"=0.7.9\""));
    assert!(workflow.contains("DX_VERSION: \"0.7.9\""));
}

#[test]
fn release_candidate_platforms_form_a_strict_dependency_chain() {
    let workflow =
        fs::read_to_string(workspace_root().join(".github/workflows/release-candidate.yml"))
            .expect("ordered release workflow");

    let web = workflow.find("\n  web:\n").expect("web release job");
    let android = workflow
        .find("\n  android:\n")
        .expect("Android release job");
    let windows = workflow
        .find("\n  windows:\n")
        .expect("Windows release job");
    let ios = workflow.find("\n  ios:\n").expect("iOS release job");

    assert!(web < android && android < windows && windows < ios);
    assert!(workflow[web..android].contains("needs: quality"));
    assert!(workflow[android..windows].contains("needs: web"));
    assert!(workflow[windows..ios].contains("needs: android"));
    assert!(workflow[ios..].contains("needs: windows"));
}

#[test]
fn unsigned_candidates_do_not_embed_distribution_credentials() {
    let workflow =
        fs::read_to_string(workspace_root().join(".github/workflows/release-candidate.yml"))
            .expect("ordered release workflow");

    assert!(workflow.contains("unsigned release candidates"));
    for forbidden in [
        "ANDROID_KEYSTORE_PASSWORD",
        "APPLE_DISTRIBUTION_CERTIFICATE",
        "WINDOWS_SIGNING_CERTIFICATE",
    ] {
        assert!(
            !workflow.contains(forbidden),
            "distribution secret {forbidden} belongs in a separate approved signing workflow"
        );
    }
}

#[test]
fn native_candidates_keep_store_permissions_and_icons_platform_specific() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/release-candidate.yml"))
        .expect("ordered release workflow");
    let mobile = fs::read_to_string(root.join("crates/shell-mobile/Dioxus.toml"))
        .expect("mobile Dioxus configuration");

    assert!(workflow.contains("--platform windows --release --features bundle"));
    assert!(workflow.contains("platforms;android-36"));
    assert!(mobile.contains("target_sdk = 36"));
    assert!(mobile.contains("compile_sdk = 36"));
    assert!(mobile.contains("app-icon-ios-1024.png"));
    assert!(!mobile.contains("photos ="));
    assert!(!mobile.contains("media-library ="));
}

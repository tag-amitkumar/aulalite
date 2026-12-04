use std::process::Command;

#[test]
fn help_lists_admin_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_aulalite-admin"))
        .arg("--help")
        .output()
        .expect("run aulalite-admin --help");

    assert!(output.status.success());

    let stdout = String::from_utf8(output.stdout).expect("help output is utf-8");
    assert!(stdout.contains("create-tenant"));
    assert!(stdout.contains("promote-platform-admin"));
}

#[test]
fn create_tenant_accepts_status_and_organization_type() {
    let output = Command::new(env!("CARGO_BIN_EXE_aulalite-admin"))
        .args(["create-tenant", "--help"])
        .output()
        .expect("run aulalite-admin create-tenant --help");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("help output is utf-8");
    assert!(stdout.contains("--status"), "{stdout}");
    assert!(stdout.contains("--organization-type"), "{stdout}");
}

#[test]
fn create_tenant_rejects_unknown_status_before_connecting() {
    // Validation runs before any database connection, so no URL is needed.
    let output = Command::new(env!("CARGO_BIN_EXE_aulalite-admin"))
        .env_remove("MIGRATION_DATABASE_URL")
        .args([
            "create-tenant",
            "--slug",
            "x",
            "--name",
            "X",
            "--owner-email",
            "owner@example.test",
            "--status",
            "suspended",
        ])
        .output()
        .expect("run aulalite-admin create-tenant");

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("stderr is utf-8");
    assert!(
        stderr.contains("--status must be 'active' or 'trialing'"),
        "{stderr}"
    );
}

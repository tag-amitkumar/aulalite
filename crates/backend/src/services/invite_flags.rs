//! `INVITE_TOKEN_ACCEPT` rollout flag for contextual invite emails +
//! token-accept sign-in. Default OFF and fail-safe: only an explicit truthy
//! value turns it on; anything else keeps the Firebase email-link path.

/// Whether invite emails are app-composed with a token-accept link
/// (`INVITE_TOKEN_ACCEPT` = 1/true/yes/on, case-insensitive). Default off.
pub fn invite_token_accept_enabled() -> bool {
    std::env::var("INVITE_TOKEN_ACCEPT")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

/// Shortest `INVITE_SESSION_SECRET` production accepts with the flag on.
pub const MIN_INVITE_SESSION_SECRET_LEN: usize = 32;

/// Production startup check: with token-accept on, the invite-session
/// signing secret must be set, at least 32 characters, and not reuse the
/// SSO session secret (a key compromise must not span both session kinds).
pub fn validate_production_invite_config(
    flag_on: bool,
    secret: Option<&str>,
    sso_secret: Option<&str>,
) -> Result<(), String> {
    if !flag_on {
        return Ok(());
    }
    let secret = secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "INVITE_TOKEN_ACCEPT is on but INVITE_SESSION_SECRET is not set".to_string()
        })?;
    if secret.chars().count() < MIN_INVITE_SESSION_SECRET_LEN {
        return Err(format!(
            "INVITE_SESSION_SECRET must be at least {MIN_INVITE_SESSION_SECRET_LEN} characters"
        ));
    }
    if sso_secret.map(str::trim) == Some(secret) {
        return Err("INVITE_SESSION_SECRET must differ from SSO_SESSION_SECRET".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn production_config_needs_a_strong_dedicated_secret_when_flag_on() {
        let strong = "s".repeat(32);
        let other = "o".repeat(40);
        // Flag off: nothing required.
        assert!(validate_production_invite_config(false, None, None).is_ok());
        // Flag on: a secret of at least 32 characters, distinct from SSO's.
        assert!(validate_production_invite_config(true, None, Some(&other)).is_err());
        assert!(validate_production_invite_config(true, Some("short"), Some(&other)).is_err());
        assert!(validate_production_invite_config(true, Some(&strong), Some(&strong)).is_err());
        assert!(validate_production_invite_config(true, Some(&strong), Some(&other)).is_ok());
        assert!(validate_production_invite_config(true, Some(&strong), None).is_ok());
    }

    #[test]
    fn flag_is_off_unless_explicitly_truthy() {
        let _guard = ENV_LOCK.lock().unwrap();
        let original = std::env::var_os("INVITE_TOKEN_ACCEPT");

        std::env::remove_var("INVITE_TOKEN_ACCEPT");
        assert!(!invite_token_accept_enabled(), "unset is off");
        for value in ["1", "true", "yes", "on", " ON "] {
            std::env::set_var("INVITE_TOKEN_ACCEPT", value);
            assert!(invite_token_accept_enabled(), "{value:?} is on");
        }
        for value in ["0", "false", "no", "off", "", "enabled", "maybe"] {
            std::env::set_var("INVITE_TOKEN_ACCEPT", value);
            assert!(!invite_token_accept_enabled(), "{value:?} is off");
        }

        match original {
            Some(v) => std::env::set_var("INVITE_TOKEN_ACCEPT", v),
            None => std::env::remove_var("INVITE_TOKEN_ACCEPT"),
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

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

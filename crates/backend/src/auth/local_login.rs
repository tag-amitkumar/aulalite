//! Environment and comparison helpers that outlived the removed local-login
//! (mock authentication) bypass.
//!
//! The bypass itself, its built-in demo identities and its routes are gone:
//! every sign-in now goes through Firebase (or an organization's SSO/LTI). The
//! module keeps its path because other code (the MediaMTX callback guard in
//! `handlers::live_sessions`, the OIDC session check, startup secret
//! hardening) imports these two helpers from here.

/// Resolve whether `APP_ENV` denotes production using a FAIL-SAFE allowlist:
/// anything that is not an explicitly-known non-production value is treated as
/// production. This prevents a typo'd or unexpected `APP_ENV` (e.g. "staging",
/// "prod-eu", "prd", or an empty string) from silently enabling mock/ephemeral
/// secret fallbacks. To run in a non-production mode you must opt in
/// explicitly with one of the known values.
pub fn is_production(app_env: &str) -> bool {
    !matches!(
        app_env.trim().to_ascii_lowercase().as_str(),
        "local" | "dev" | "development" | "test" | "ci"
    )
}

/// Constant-time byte-slice comparison. Returns true iff the two slices have
/// identical length and identical contents. Branches on length only — the
/// inner loop reads every byte regardless of mismatch.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::{constant_time_eq, is_production};

    #[test]
    fn only_known_non_production_values_disable_production_mode() {
        for value in ["local", "dev", "development", "test", "ci", " LOCAL "] {
            assert!(!is_production(value), "{value:?} is non-production");
        }
        for value in ["production", "prod", "staging", ""] {
            assert!(
                is_production(value),
                "{value:?} must fail safe to production"
            );
        }
    }

    #[test]
    fn constant_time_eq_matches_only_identical_bytes() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
        assert!(constant_time_eq(b"", b""));
    }
}

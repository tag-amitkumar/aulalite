use chrono::Utc;

use crate::auth::verify::FirebaseClaims;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLoginProfile {
    pub name: String,
    pub token: String,
    pub password: String,
    pub email: String,
    pub display_name: String,
    pub firebase_uid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLoginPublicProfile {
    pub name: String,
    pub email: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLoginConfig {
    pub app_env: String,
    pub enabled: bool,
    pub email: String,
    pub profiles: Vec<LocalLoginProfile>,
}

impl LocalLoginConfig {
    pub fn from_env() -> Self {
        let teacher_email = std::env::var("LOCAL_LOGIN_EMAIL")
            .unwrap_or_else(|_| "local.teacher@example.test".into());
        let student_email = std::env::var("LOCAL_LOGIN_STUDENT_EMAIL")
            .unwrap_or_else(|_| "local.student@example.test".into());
        let teacher = LocalLoginProfile {
            name: "teacher".into(),
            token: env_first_non_empty(&["LOCAL_LOGIN_TEACHER_TOKEN", "LOCAL_LOGIN_TOKEN"]),
            password: std::env::var("LOCAL_LOGIN_TEACHER_PASSWORD").unwrap_or_default(),
            email: teacher_email.clone(),
            display_name: std::env::var("LOCAL_LOGIN_DISPLAY_NAME")
                .unwrap_or_else(|_| "Local Teacher".into()),
            firebase_uid: std::env::var("LOCAL_LOGIN_FIREBASE_UID")
                .unwrap_or_else(|_| firebase_uid_for_email(&teacher_email)),
        };
        let student = LocalLoginProfile {
            name: "student".into(),
            token: std::env::var("LOCAL_LOGIN_STUDENT_TOKEN").unwrap_or_default(),
            password: std::env::var("LOCAL_LOGIN_STUDENT_PASSWORD").unwrap_or_default(),
            email: student_email.clone(),
            display_name: std::env::var("LOCAL_LOGIN_STUDENT_DISPLAY_NAME")
                .unwrap_or_else(|_| "Local Student".into()),
            firebase_uid: std::env::var("LOCAL_LOGIN_STUDENT_FIREBASE_UID")
                .unwrap_or_else(|_| firebase_uid_for_email(&student_email)),
        };
        // Optional second student, so a local live class can be tested with
        // more than one distinct viewer. Added only when its own email is set,
        // so the default profile set is byte-for-byte what it was before and
        // nothing changes for an environment that does not ask for it. It is
        // gated by exactly the same `enabled` + non-production checks as the
        // other profiles — see `is_enabled`.
        let student2_email = std::env::var("LOCAL_LOGIN_STUDENT2_EMAIL").unwrap_or_default();
        let mut profiles = vec![teacher, student];
        if !student2_email.trim().is_empty() {
            profiles.push(LocalLoginProfile {
                name: "student2".into(),
                token: std::env::var("LOCAL_LOGIN_STUDENT2_TOKEN").unwrap_or_default(),
                password: std::env::var("LOCAL_LOGIN_STUDENT2_PASSWORD").unwrap_or_default(),
                // Treat a blank value as absent, not as an override. Compose
                // passes unset optional vars through as empty strings, and an
                // empty firebase_uid silently fails `is_complete_profile`,
                // which surfaces only as "invalid credentials" at login.
                display_name: non_empty_env("LOCAL_LOGIN_STUDENT2_DISPLAY_NAME")
                    .unwrap_or_else(|| "Local Student 2".into()),
                firebase_uid: non_empty_env("LOCAL_LOGIN_STUDENT2_FIREBASE_UID")
                    .unwrap_or_else(|| firebase_uid_for_email(&student2_email)),
                email: student2_email,
            });
        }

        Self::from_profiles(
            std::env::var("APP_ENV").unwrap_or_else(|_| "production".into()),
            env_bool("LOCAL_LOGIN_BYPASS_ENABLED"),
            profiles,
        )
    }

    pub fn from_profiles(
        app_env: impl Into<String>,
        enabled: bool,
        profiles: Vec<LocalLoginProfile>,
    ) -> Self {
        let email = profiles
            .iter()
            .find(|profile| is_complete_profile(profile))
            .or_else(|| profiles.first())
            .map(|profile| profile.email.clone())
            .unwrap_or_default();
        Self {
            app_env: app_env.into(),
            enabled,
            email,
            profiles,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled && !self.is_production() && self.profiles.iter().any(is_complete_profile)
    }

    pub fn public_profiles(&self) -> Vec<LocalLoginPublicProfile> {
        if !self.is_enabled() {
            return Vec::new();
        }
        self.profiles
            .iter()
            .filter(|profile| is_complete_profile(profile))
            .map(|profile| LocalLoginPublicProfile {
                name: profile.name.clone(),
                email: profile.email.clone(),
                display_name: profile.display_name.clone(),
            })
            .collect()
    }

    pub fn default_profile(&self) -> Option<&LocalLoginProfile> {
        if !self.is_enabled() {
            return None;
        }
        self.profiles
            .iter()
            .find(|profile| is_complete_profile(profile))
    }

    pub fn profile(&self, name: &str) -> Option<&LocalLoginProfile> {
        if !self.is_enabled() {
            return None;
        }
        self.profiles
            .iter()
            .find(|profile| profile.name == name && is_complete_profile(profile))
    }

    pub fn profile_for_token(&self, token: &str) -> Option<&LocalLoginProfile> {
        if !self.is_enabled() {
            return None;
        }
        self.profiles.iter().find(|profile| {
            is_complete_profile(profile)
                    // Constant-time like the password path: the bypass token is
                    // a bearer credential even though this route is dev-only.
                    && constant_time_eq(profile.token.as_bytes(), token.as_bytes())
        })
    }

    pub fn profile_for_email_password(
        &self,
        email: &str,
        password: &str,
    ) -> Option<&LocalLoginProfile> {
        if !self.is_enabled() {
            return None;
        }
        let email_lc = email.trim().to_ascii_lowercase();
        self.profiles.iter().find(|p| {
            is_complete_profile(p)
                && p.email.trim().to_ascii_lowercase() == email_lc
                && constant_time_eq(p.password.as_bytes(), password.as_bytes())
        })
    }

    pub fn is_token(&self, token: &str) -> bool {
        self.profile_for_token(token).is_some()
    }

    pub fn claims_for_token(&self, token: &str) -> Option<FirebaseClaims> {
        self.profile_for_token(token).map(claims_for_profile)
    }

    fn is_production(&self) -> bool {
        is_production(&self.app_env)
    }
}

/// Resolve whether `APP_ENV` denotes production using a FAIL-SAFE allowlist:
/// anything that is not an explicitly-known non-production value is treated as
/// production. This prevents a typo'd or unexpected `APP_ENV` (e.g. "staging",
/// "prod-eu", "prd", or an empty string) from silently enabling the local-login
/// bypass or the mock/ephemeral secret fallbacks. To run in a non-production
/// mode you must opt in explicitly with one of the known values.
pub fn is_production(app_env: &str) -> bool {
    !matches!(
        app_env.trim().to_ascii_lowercase().as_str(),
        "local" | "dev" | "development" | "test" | "ci"
    )
}

impl LocalLoginProfile {
    pub fn claims(&self) -> FirebaseClaims {
        claims_for_profile(self)
    }
}

fn claims_for_profile(profile: &LocalLoginProfile) -> FirebaseClaims {
    let now = Utc::now().timestamp();
    FirebaseClaims {
        sub: profile.firebase_uid.clone(),
        email: Some(profile.email.clone()),
        email_verified: Some(true),
        name: Some(profile.display_name.clone()),
        picture: None,
        aud: "local-login-bypass".into(),
        iss: "local-login-bypass".into(),
        exp: now + 24 * 60 * 60,
        iat: now,
        auth_time: Some(now),
    }
}

fn is_complete_profile(profile: &LocalLoginProfile) -> bool {
    !profile.name.trim().is_empty()
        && !profile.token.trim().is_empty()
        && !profile.password.trim().is_empty()
        && !profile.email.trim().is_empty()
        && !profile.firebase_uid.trim().is_empty()
}

fn env_bool(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn env_first_non_empty(names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_default()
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

/// Reads an env var, treating an empty or whitespace-only value as unset.
fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn firebase_uid_for_email(email: &str) -> String {
    let safe_email: String = email
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    format!("local-login-{safe_email}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, email: &str, password: &str, token: &str) -> LocalLoginProfile {
        LocalLoginProfile {
            name: name.to_string(),
            token: token.to_string(),
            password: password.to_string(),
            email: email.to_string(),
            display_name: format!("Display {name}"),
            firebase_uid: format!("uid-{name}"),
        }
    }

    fn config_with(profiles: Vec<LocalLoginProfile>) -> LocalLoginConfig {
        LocalLoginConfig::from_profiles("local", true, profiles)
    }

    #[test]
    fn profile_for_email_password_matches_exact_email_and_password() {
        let cfg = config_with(vec![profile(
            "teacher",
            "t@example.test",
            "teacher-pass",
            "t-token",
        )]);
        let hit = cfg.profile_for_email_password("t@example.test", "teacher-pass");
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().name, "teacher");
    }

    #[test]
    fn profile_for_email_password_is_email_case_insensitive() {
        let cfg = config_with(vec![profile(
            "teacher",
            "t@example.test",
            "teacher-pass",
            "t-token",
        )]);
        assert!(cfg
            .profile_for_email_password("T@Example.TEST", "teacher-pass")
            .is_some());
    }

    #[test]
    fn profile_for_email_password_rejects_wrong_password() {
        let cfg = config_with(vec![profile(
            "teacher",
            "t@example.test",
            "teacher-pass",
            "t-token",
        )]);
        assert!(cfg
            .profile_for_email_password("t@example.test", "wrong")
            .is_none());
    }

    #[test]
    fn profile_for_email_password_returns_none_when_disabled() {
        let cfg = LocalLoginConfig::from_profiles(
            "production",
            true,
            vec![profile(
                "teacher",
                "t@example.test",
                "teacher-pass",
                "t-token",
            )],
        );
        assert!(cfg
            .profile_for_email_password("t@example.test", "teacher-pass")
            .is_none());
    }

    #[test]
    fn profile_without_password_is_incomplete() {
        let cfg = config_with(vec![profile("teacher", "t@example.test", "", "t-token")]);
        assert!(cfg
            .profile_for_email_password("t@example.test", "")
            .is_none());
    }
}

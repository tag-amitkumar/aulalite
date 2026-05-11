use chrono::Utc;

use crate::auth::verify::FirebaseClaims;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLoginProfile {
    pub name: String,
    pub token: String,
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
            email: teacher_email.clone(),
            display_name: std::env::var("LOCAL_LOGIN_DISPLAY_NAME")
                .unwrap_or_else(|_| "Local Teacher".into()),
            firebase_uid: std::env::var("LOCAL_LOGIN_FIREBASE_UID")
                .unwrap_or_else(|_| firebase_uid_for_email(&teacher_email)),
        };
        let student = LocalLoginProfile {
            name: "student".into(),
            token: std::env::var("LOCAL_LOGIN_STUDENT_TOKEN").unwrap_or_default(),
            email: student_email.clone(),
            display_name: std::env::var("LOCAL_LOGIN_STUDENT_DISPLAY_NAME")
                .unwrap_or_else(|_| "Local Student".into()),
            firebase_uid: std::env::var("LOCAL_LOGIN_STUDENT_FIREBASE_UID")
                .unwrap_or_else(|_| firebase_uid_for_email(&student_email)),
        };
        Self::from_profiles(
            &std::env::var("APP_ENV").unwrap_or_else(|_| "production".into()),
            env_bool("LOCAL_LOGIN_BYPASS_ENABLED"),
            vec![teacher, student],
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
        self.profiles
            .iter()
            .find(|profile| is_complete_profile(profile) && profile.token == token)
    }

    pub fn is_token(&self, token: &str) -> bool {
        self.profile_for_token(token).is_some()
    }

    pub fn claims_for_token(&self, token: &str) -> Option<FirebaseClaims> {
        self.profile_for_token(token).map(claims_for_profile)
    }

    fn is_production(&self) -> bool {
        matches!(
            self.app_env.trim().to_ascii_lowercase().as_str(),
            "production" | "prod"
        )
    }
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

fn firebase_uid_for_email(email: &str) -> String {
    let safe_email: String = email
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    format!("local-login-{safe_email}")
}

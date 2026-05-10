use chrono::Utc;

use crate::auth::verify::FirebaseClaims;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLoginConfig {
    pub app_env: String,
    pub enabled: bool,
    pub token: String,
    pub email: String,
    pub display_name: String,
    pub firebase_uid: String,
}

impl LocalLoginConfig {
    pub fn from_env() -> Self {
        let email = std::env::var("LOCAL_LOGIN_EMAIL")
            .unwrap_or_else(|_| "local.teacher@example.test".into());
        Self {
            app_env: std::env::var("APP_ENV").unwrap_or_else(|_| "production".into()),
            enabled: env_bool("LOCAL_LOGIN_BYPASS_ENABLED"),
            token: std::env::var("LOCAL_LOGIN_TOKEN").unwrap_or_default(),
            display_name: std::env::var("LOCAL_LOGIN_DISPLAY_NAME")
                .unwrap_or_else(|_| "Local Teacher".into()),
            firebase_uid: std::env::var("LOCAL_LOGIN_FIREBASE_UID")
                .unwrap_or_else(|_| firebase_uid_for_email(&email)),
            email,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
            && !self.is_production()
            && !self.token.trim().is_empty()
            && !self.email.trim().is_empty()
            && !self.firebase_uid.trim().is_empty()
    }

    pub fn is_token(&self, token: &str) -> bool {
        self.is_enabled() && self.token == token
    }

    pub fn claims(&self) -> FirebaseClaims {
        let now = Utc::now().timestamp();
        FirebaseClaims {
            sub: self.firebase_uid.clone(),
            email: Some(self.email.clone()),
            email_verified: Some(true),
            name: Some(self.display_name.clone()),
            picture: None,
            aud: "local-login-bypass".into(),
            iss: "local-login-bypass".into(),
            exp: now + 24 * 60 * 60,
            iat: now,
            auth_time: Some(now),
        }
    }

    fn is_production(&self) -> bool {
        matches!(
            self.app_env.trim().to_ascii_lowercase().as_str(),
            "production" | "prod"
        )
    }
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

fn firebase_uid_for_email(email: &str) -> String {
    let safe_email: String = email
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    format!("local-login-{safe_email}")
}

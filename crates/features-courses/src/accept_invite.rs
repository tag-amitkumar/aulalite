// crates/features-courses/src/accept_invite.rs
use design_system::{
    Button, ButtonVariant, Card, EmptyState, EmptyStateVariant, Field, FormError, Input, Loading,
    PageHeader, PageHeaderVariant,
};
use dioxus::prelude::*;

/// Shortest password the claim form accepts (Firebase's own minimum is 6).
pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Clone, PartialEq)]
pub enum AcceptState {
    Loading,
    /// A signed-in person accepted a course invitation.
    Success {
        course_title: String,
        course_slug: String,
    },
    Failure {
        reason: String,
    },
    /// Token-accept: the invited email already has an AulaLite account, so
    /// the person signs in with it. Member and parent invitations are then
    /// accepted by verified email; a course invitation (`course`) only by its
    /// link, so that person opens the link again once signed in.
    AlreadyRegistered {
        email: String,
        course: bool,
    },
    /// Token-accept: the invite session is in hand; accepting the invitation.
    Establishing,
    /// Token-accept: accepted under a temporary session; the person now
    /// creates the password they will sign in with from now on.
    ClaimPrompt {
        email: String,
        course_title: Option<String>,
        busy: bool,
        error: Option<String>,
    },
    /// Token-accept finished: a durable login is linked to the invitation.
    Done {
        course_slug: Option<String>,
    },
}

/// Client-side check before asking Firebase to create the account.
pub fn validate_new_password(password: &str, confirm: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(format!(
            "Use at least {MIN_PASSWORD_LEN} characters for your password."
        ));
    }
    if password != confirm {
        return Err("The two passwords don’t match.".into());
    }
    Ok(())
}

#[derive(Props, Clone, PartialEq)]
pub struct AcceptInviteProps {
    pub state: AcceptState,
    /// Called with the chosen password from the claim form.
    #[props(default)]
    pub on_claim: Option<EventHandler<String>>,
}

#[component]
fn ClaimForm(
    email: String,
    course_title: Option<String>,
    busy: bool,
    error: Option<String>,
    on_claim: Option<EventHandler<String>>,
) -> Element {
    let mut password = use_signal(String::new);
    let mut confirm = use_signal(String::new);
    let mut local_error = use_signal(|| Option::<String>::None);
    let subtitle = match &course_title {
        Some(title) => format!(
            "You’ve joined {title}. Create a password for {email} so you can sign in again."
        ),
        None => format!(
            "Your invitation is accepted. Create a password for {email} so you can sign in again."
        ),
    };
    let shown_error = local_error.read().clone().or(error);
    rsx! {
        PageHeader {
            kicker: "Invitation".to_string(),
            title: "Create your password".to_string(),
            subtitle,
            variant: PageHeaderVariant::Hero,
        }
        form {
            onsubmit: move |e| {
                e.prevent_default();
                let chosen = password.read().clone();
                match validate_new_password(&chosen, &confirm.read()) {
                    Ok(()) => {
                        local_error.set(None);
                        if let Some(handler) = on_claim {
                            handler.call(chosen);
                        }
                    }
                    Err(message) => local_error.set(Some(message)),
                }
            },
            Field {
                label: "Email".to_string(),
                Input {
                    value: email.clone(),
                    input_type: "email".to_string(),
                    disabled: true,
                    on_input: move |_: String| {},
                }
            }
            Field {
                label: "Password".to_string(),
                Input {
                    value: password.read().clone(),
                    input_type: "password".to_string(),
                    disabled: busy,
                    on_input: move |v: String| password.set(v),
                }
            }
            Field {
                label: "Confirm password".to_string(),
                Input {
                    value: confirm.read().clone(),
                    input_type: "password".to_string(),
                    disabled: busy,
                    on_input: move |v: String| confirm.set(v),
                }
            }
            FormError { message: shown_error }
            div { class: "actions",
                if busy {
                    Loading {
                        message: "Check your inbox: open the verification link we just sent, and this page continues on its own.".to_string(),
                    }
                } else {
                    Button {
                        label: "Create password".to_string(),
                        variant: ButtonVariant::Primary,
                        button_type: "submit".to_string(),
                        disabled: busy,
                        on_click: move |_| {},
                    }
                }
            }
        }
    }
}

#[component]
pub fn AcceptInvite(props: AcceptInviteProps) -> Element {
    rsx! {
        div { class: "accept-page workflow-page motion-page",
            Card {
                match &props.state {
                    AcceptState::Loading => rsx! {
                        Loading { message: "Accepting your invitation…".to_string() }
                    },
                    AcceptState::Establishing => rsx! {
                        Loading { message: "Setting up your invitation…".to_string() }
                    },
                    AcceptState::AlreadyRegistered { email, course } => rsx! {
                        EmptyState {
                            variant: EmptyStateVariant::Accent,
                            title: "Sign in to accept".to_string(),
                            description: if *course {
                                format!(
                                    "You already have an AulaLite account for {email}. Sign in with it, then open this invitation link again to join the course."
                                )
                            } else {
                                format!(
                                    "You already have an AulaLite account for {email}. Sign in with it and your invitation is accepted automatically."
                                )
                            },
                            cta: rsx! {
                                a { class: "ds-button ds-button--primary", href: "/login", "Sign in" }
                            },
                        }
                    },
                    AcceptState::ClaimPrompt { email, course_title, busy, error } => rsx! {
                        ClaimForm {
                            email: email.clone(),
                            course_title: course_title.clone(),
                            busy: *busy,
                            error: error.clone(),
                            on_claim: props.on_claim,
                        }
                    },
                    AcceptState::Done { course_slug } => {
                        let href = match course_slug {
                            Some(slug) if !slug.is_empty() => format!("/courses/{slug}"),
                            _ => "/".to_string(),
                        };
                        rsx! {
                            EmptyState {
                                variant: EmptyStateVariant::Accent,
                                title: "You’re all set".to_string(),
                                description: "Your invitation is accepted and your password is ready. Next time, sign in with your email and password.".to_string(),
                                cta: rsx! {
                                    a { class: "ds-button ds-button--primary", href: "{href}", "Continue →" }
                                },
                            }
                        }
                    },
                    AcceptState::Success { course_title, course_slug } => rsx! {
                        EmptyState {
                            variant: EmptyStateVariant::Accent,
                            title: format!("Welcome to {course_title}"),
                            description: "You're now enrolled.".to_string(),
                            cta: rsx! {
                                a { class: "ds-button ds-button--primary", href: "/courses/{course_slug}", "Go to course →" }
                            },
                        }
                    },
                    AcceptState::Failure { reason } => rsx! {
                        EmptyState {
                            variant: EmptyStateVariant::Default,
                            title: "We couldn't accept this invite".to_string(),
                            description: reason.clone(),
                            cta: rsx! {
                                a { class: "ds-button ds-button--secondary", href: "/", "Back to dashboard" }
                            },
                        }
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(state: AcceptState) -> String {
        let mut vdom = VirtualDom::new_with_props(
            AcceptInvite,
            AcceptInviteProps {
                state,
                on_claim: None,
            },
        );
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    #[test]
    fn accept_page_renders_each_state() {
        assert!(render(AcceptState::Loading).contains("Accepting your invitation"));
        assert!(render(AcceptState::Establishing).contains("Setting up your invitation"));

        let claim = render(AcceptState::ClaimPrompt {
            email: "asha@example.test".into(),
            course_title: Some("Class 10 Physics".into()),
            busy: false,
            error: None,
        });
        assert!(claim.contains("Create your password"), "{claim}");
        assert!(claim.contains("asha@example.test"), "{claim}");
        assert!(claim.contains("Class 10 Physics"), "{claim}");
        assert!(claim.contains("type=\"password\""), "{claim}");

        let busy = render(AcceptState::ClaimPrompt {
            email: "asha@example.test".into(),
            course_title: None,
            busy: true,
            error: Some("That password is too weak.".into()),
        });
        assert!(busy.contains("Check your inbox"), "{busy}");
        assert!(busy.contains("That password is too weak."), "{busy}");

        let done = render(AcceptState::Done {
            course_slug: Some("physics".into()),
        });
        assert!(done.contains("You’re all set"), "{done}");
        assert!(done.contains("href=\"/courses/physics\""), "{done}");
        let done_no_course = render(AcceptState::Done { course_slug: None });
        assert!(done_no_course.contains("href=\"/\""), "{done_no_course}");

        let failure = render(AcceptState::Failure {
            reason: "This invitation link is no longer valid.".into(),
        });
        assert!(failure.contains("This invitation link is no longer valid."));
    }

    #[test]
    fn new_password_needs_length_and_a_matching_confirmation() {
        assert!(validate_new_password("short", "short").is_err());
        assert!(validate_new_password("long-enough-1", "long-enough-2").is_err());
        assert_eq!(validate_new_password("long-enough", "long-enough"), Ok(()));
    }

    #[test]
    fn accept_page_shows_sign_in_cta_when_already_registered() {
        let html = render(AcceptState::AlreadyRegistered {
            email: "asha@example.test".into(),
            course: false,
        });
        assert!(html.contains("already have an AulaLite account"), "{html}");
        assert!(html.contains("asha@example.test"), "{html}");
        assert!(html.contains("accepted automatically"), "{html}");
        assert!(html.contains("href=\"/login\""), "{html}");
    }

    /// Course invitations are accepted by their link, not by email at
    /// sign-in: the person must come back to the link after signing in.
    #[test]
    fn already_registered_course_invitee_is_told_to_reopen_the_link() {
        let html = render(AcceptState::AlreadyRegistered {
            email: "asha@example.test".into(),
            course: true,
        });
        assert!(html.contains("open this invitation link again"), "{html}");
        assert!(!html.contains("accepted automatically"), "{html}");
    }
}

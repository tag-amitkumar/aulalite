//! App-composed invitation emails (contextual invite emails design, spec §5).
//!
//! Every invite email names who is inviting, the organization, and exactly
//! what the recipient is invited to. The copy is the approved contract in the
//! spec; change it only together with the spec. Every interpolated value is
//! escaped in the HTML part; the plain-text part mirrors it without markup.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteEmailKind {
    CourseStudent,
    CourseTeacher,
    CourseTa,
    OrgMember,
    ParentLink,
    Admin,
}

/// Values filled into the copy. `role` is a tenant role code (`teacher`,
/// `ta`, `org_admin`, `student`, …) and is rendered with its human label.
#[derive(Debug, Clone, Copy)]
pub struct InviteEmailContext<'a> {
    pub inviter: &'a str,
    pub org: &'a str,
    pub course: Option<&'a str>,
    pub role: Option<&'a str>,
    pub student: Option<&'a str>,
    pub accept_url: &'a str,
    /// Human-readable expiry date; `None` for invitations that never expire
    /// (member/parent), which drops the "expires on" sentence.
    pub expiry: Option<&'a str>,
}

const IGNORE_LINE: &str = "If you weren’t expecting it, you can safely ignore this email.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposedEmail {
    pub subject: String,
    pub html: String,
    pub text: String,
}

use super::notifications::{html_attr_escape, html_escape};

/// The interpolated values, either raw (text part, subject) or HTML-escaped.
struct Values {
    inviter: String,
    org: String,
    course: String,
    student: String,
}

/// Human label for a tenant role code, with its indefinite article.
fn role_label(role: Option<&str>) -> &'static str {
    match role.unwrap_or("") {
        "teacher" => "a teacher",
        "ta" => "a teaching assistant",
        "org_admin" => "an administrator",
        "org_owner" => "an owner",
        "student" => "a student",
        "parent" => "a parent",
        _ => "a member",
    }
}

/// Headline and body paragraphs for `kind`, filled from `v` (spec §5).
fn copy(kind: InviteEmailKind, role: Option<&str>, v: &Values) -> (String, [String; 2]) {
    let Values {
        inviter,
        org,
        course,
        student,
    } = v;
    match kind {
        InviteEmailKind::CourseStudent => (
            format!("{inviter} invited you to join {course}."),
            [
                format!("{inviter} has invited you to join the course {course} at {org} as a student."),
                "You’ll attend live classes in your browser and can revisit the recording of every session afterwards.".into(),
            ],
        ),
        InviteEmailKind::CourseTeacher => (
            format!("{inviter} invited you to teach {course}."),
            [
                format!("{inviter} has invited you to join {course} at {org} as a teacher."),
                "As a teacher you can run the live classroom, build lessons and modules, take attendance, and grade your students’ work.".into(),
            ],
        ),
        InviteEmailKind::CourseTa => (
            format!("{inviter} invited you to assist with {course}."),
            [
                format!("{inviter} has invited you to join {course} at {org} as a teaching assistant."),
                "You’ll help run live sessions and support students, with access to the class roster and coursework.".into(),
            ],
        ),
        InviteEmailKind::OrgMember => (
            format!("{inviter} invited you to join {org}."),
            [
                format!("{inviter} has invited you to join {org} as {}.", role_label(role)),
                if role == Some("student") {
                    "This gives you a student seat in the academy — you’ll be able to join your courses and live classes once you’re in.".into()
                } else {
                    "This gives you a staff seat in the academy — you’ll be able to create and teach courses once you’re in.".into()
                },
            ],
        ),
        InviteEmailKind::ParentLink => (
            format!("Follow {student}’s learning at {org}."),
            [
                format!("{inviter} has invited you to follow {student}’s learning at {org} as a parent."),
                format!("A parent account lets you see {student}’s classes, attendance, and progress. You won’t be able to change coursework."),
            ],
        ),
        InviteEmailKind::Admin => (
            format!("You’ve been invited to administer {org}."),
            [
                format!("You’ve been invited to administer the {org} academy on AulaLite."),
                "As an administrator you manage members, courses, billing, and academy settings.".into(),
            ],
        ),
    }
}

/// The subject line (spec §5) from raw values. It is a plain-text header, so
/// values are not HTML-escaped; line breaks are flattened to spaces.
fn subject(kind: InviteEmailKind, role: Option<&str>, v: &Values) -> String {
    let Values {
        inviter,
        org,
        course,
        student,
    } = v;
    let s = match kind {
        InviteEmailKind::CourseStudent => {
            format!("{inviter} invited you to join “{course}” at {org}")
        }
        InviteEmailKind::CourseTeacher => {
            format!("{inviter} invited you to teach “{course}” at {org}")
        }
        InviteEmailKind::CourseTa => {
            format!("{inviter} invited you to assist with “{course}” at {org}")
        }
        InviteEmailKind::OrgMember => {
            format!(
                "{inviter} invited you to join {org} as {}",
                role_label(role)
            )
        }
        InviteEmailKind::ParentLink => {
            format!("{inviter} invited you to follow {student}’s learning at {org}")
        }
        InviteEmailKind::Admin => format!("You’ve been invited to administer {org} on AulaLite"),
    };
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub fn build_invite_email(kind: InviteEmailKind, ctx: &InviteEmailContext) -> ComposedEmail {
    let raw = Values {
        inviter: ctx.inviter.to_string(),
        org: ctx.org.to_string(),
        course: ctx.course.unwrap_or("").to_string(),
        student: ctx.student.unwrap_or("").to_string(),
    };
    let escaped = Values {
        inviter: html_escape(&raw.inviter),
        org: html_escape(&raw.org),
        course: html_escape(&raw.course),
        student: html_escape(&raw.student),
    };

    let (headline, [p1, p2]) = copy(kind, ctx.role, &raw);
    let text_footer = match ctx.expiry {
        Some(expiry) => format!("This invitation expires on {expiry}. {IGNORE_LINE}"),
        None => IGNORE_LINE.to_string(),
    };
    let text = format!(
        "AulaLite\n\n{headline}\n\n{p1}\n\n{p2}\n\nAccept invitation: {url}\n\n{text_footer}\n",
        url = ctx.accept_url,
    );

    let (headline, [p1, p2]) = copy(kind, ctx.role, &escaped);
    let href = html_attr_escape(ctx.accept_url);
    let url_text = html_escape(ctx.accept_url);
    let html_footer = match ctx.expiry {
        Some(expiry) => format!(
            "This invitation expires on <strong>{}</strong>. {IGNORE_LINE}",
            html_escape(expiry)
        ),
        None => IGNORE_LINE.to_string(),
    };
    let html = format!(
        "<!doctype html><html><body style=\"margin:0;padding:24px;background:#f6f4ef;\
font-family:Helvetica,Arial,sans-serif;color:#1f1d1a;\">\
<div style=\"max-width:560px;margin:0 auto;background:#ffffff;border-radius:12px;padding:32px;\">\
<p style=\"margin:0 0 24px;font-size:20px;font-weight:700;letter-spacing:-0.01em;\">AulaLite</p>\
<p style=\"margin:0 0 16px;font-size:18px;\"><strong>{headline}</strong></p>\
<p style=\"margin:0 0 12px;font-size:15px;line-height:1.5;\">{p1}</p>\
<p style=\"margin:0 0 24px;font-size:15px;line-height:1.5;\">{p2}</p>\
<p style=\"margin:0 0 12px;\"><a href=\"{href}\" style=\"display:inline-block;background:#1f1d1a;\
color:#ffffff;text-decoration:none;padding:12px 20px;border-radius:8px;font-weight:600;\">Accept invitation</a></p>\
<p style=\"margin:0 0 24px;font-size:13px;color:#5c5852;word-break:break-all;\">{url_text}</p>\
<p style=\"margin:0;font-size:12px;color:#5c5852;\">{html_footer}</p>\
</div></body></html>"
    );

    ComposedEmail {
        subject: subject(kind, ctx.role, &raw),
        html,
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://aula.example/accept-invite/tok123";

    fn ctx<'a>() -> InviteEmailContext<'a> {
        InviteEmailContext {
            inviter: "Priya",
            org: "Resonance Learning",
            course: Some("Class 10 Physics"),
            role: Some("teacher"),
            student: Some("Aarav"),
            accept_url: URL,
            expiry: Some("28 November 2026"),
        }
    }

    #[test]
    fn invites_without_expiry_omit_the_expiry_sentence() {
        let mut c = ctx();
        c.expiry = None;
        let email = build_invite_email(InviteEmailKind::ParentLink, &c);
        for part in [&email.html, &email.text] {
            assert!(!part.contains("expires"), "{part}");
            assert!(part.contains("If you weren’t expecting it, you can safely ignore this email."));
        }
    }

    /// The HTML and text parts both carry the headline, every body sentence,
    /// the accept URL, the expiry and the shared footer.
    fn assert_parts(email: &ComposedEmail, headline: &str, body: &[&str]) {
        for part in [&email.html, &email.text] {
            assert!(
                part.contains(headline),
                "missing headline {headline:?} in {part}"
            );
            for sentence in body {
                assert!(part.contains(sentence), "missing {sentence:?} in {part}");
            }
            assert!(part.contains(URL), "missing accept url in {part}");
            assert!(
                part.contains("28 November 2026"),
                "missing expiry in {part}"
            );
            assert!(part.contains("This invitation expires on"));
            assert!(part.contains("If you weren’t expecting it, you can safely ignore this email."));
        }
        assert!(email.html.contains("AulaLite"), "wordmark header");
        assert!(email.html.contains("Accept invitation"), "accept button");
        assert!(email.html.contains(&format!("href=\"{URL}\"")));
        assert!(
            !email.text.contains('<'),
            "text part has no markup: {}",
            email.text
        );
    }

    #[test]
    fn course_student_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::CourseStudent, &ctx());
        assert_eq!(
            email.subject,
            "Priya invited you to join “Class 10 Physics” at Resonance Learning"
        );
        assert_parts(
            &email,
            "Priya invited you to join Class 10 Physics.",
            &[
                "Priya has invited you to join the course Class 10 Physics at Resonance Learning as a student.",
                "You’ll attend live classes in your browser and can revisit the recording of every session afterwards.",
            ],
        );
    }

    #[test]
    fn course_teacher_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::CourseTeacher, &ctx());
        assert_eq!(
            email.subject,
            "Priya invited you to teach “Class 10 Physics” at Resonance Learning"
        );
        assert_parts(
            &email,
            "Priya invited you to teach Class 10 Physics.",
            &[
                "Priya has invited you to join Class 10 Physics at Resonance Learning as a teacher.",
                "As a teacher you can run the live classroom, build lessons and modules, take attendance, and grade your students’ work.",
            ],
        );
    }

    #[test]
    fn course_ta_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::CourseTa, &ctx());
        assert_eq!(
            email.subject,
            "Priya invited you to assist with “Class 10 Physics” at Resonance Learning"
        );
        assert_parts(
            &email,
            "Priya invited you to assist with Class 10 Physics.",
            &[
                "Priya has invited you to join Class 10 Physics at Resonance Learning as a teaching assistant.",
                "You’ll help run live sessions and support students, with access to the class roster and coursework.",
            ],
        );
    }

    #[test]
    fn org_member_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::OrgMember, &ctx());
        assert_eq!(
            email.subject,
            "Priya invited you to join Resonance Learning as a teacher"
        );
        assert_parts(
            &email,
            "Priya invited you to join Resonance Learning.",
            &[
                "Priya has invited you to join Resonance Learning as a teacher.",
                "This gives you a staff seat in the academy — you’ll be able to create and teach courses once you’re in.",
            ],
        );
    }

    #[test]
    fn org_member_uses_human_role_labels_and_articles() {
        let mut c = ctx();
        c.role = Some("org_admin");
        let email = build_invite_email(InviteEmailKind::OrgMember, &c);
        assert_eq!(
            email.subject,
            "Priya invited you to join Resonance Learning as an administrator"
        );
        c.role = Some("ta");
        let email = build_invite_email(InviteEmailKind::OrgMember, &c);
        assert_eq!(
            email.subject,
            "Priya invited you to join Resonance Learning as a teaching assistant"
        );
    }

    #[test]
    fn org_member_student_role_gets_a_student_second_line() {
        let mut c = ctx();
        c.role = Some("student");
        let email = build_invite_email(InviteEmailKind::OrgMember, &c);
        assert_eq!(
            email.subject,
            "Priya invited you to join Resonance Learning as a student"
        );
        assert!(!email.text.contains("staff seat"), "{}", email.text);
        assert!(email.text.contains("student"), "{}", email.text);
    }

    #[test]
    fn parent_link_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::ParentLink, &ctx());
        assert_eq!(
            email.subject,
            "Priya invited you to follow Aarav’s learning at Resonance Learning"
        );
        assert_parts(
            &email,
            "Follow Aarav’s learning at Resonance Learning.",
            &[
                "Priya has invited you to follow Aarav’s learning at Resonance Learning as a parent.",
                "A parent account lets you see Aarav’s classes, attendance, and progress. You won’t be able to change coursework.",
            ],
        );
    }

    #[test]
    fn admin_subject_and_body_match_spec() {
        let email = build_invite_email(InviteEmailKind::Admin, &ctx());
        assert_eq!(
            email.subject,
            "You’ve been invited to administer Resonance Learning on AulaLite"
        );
        assert_parts(
            &email,
            "You’ve been invited to administer Resonance Learning.",
            &[
                "You’ve been invited to administer the Resonance Learning academy on AulaLite.",
                "As an administrator you manage members, courses, billing, and academy settings.",
            ],
        );
    }

    #[test]
    fn interpolated_fields_are_escaped() {
        let mut c = ctx();
        c.course = Some(r#"<b>C</b> & "x""#);
        c.inviter = "<i>Eve</i>";
        c.accept_url = r#"https://aula.example/a"><script>alert(1)</script>"#;
        let email = build_invite_email(InviteEmailKind::CourseStudent, &c);
        assert!(
            email
                .html
                .contains("&lt;b&gt;C&lt;/b&gt; &amp; &quot;x&quot;"),
            "{}",
            email.html
        );
        assert!(email.html.contains("&lt;i&gt;Eve&lt;/i&gt;"));
        assert!(
            !email.html.contains("<b>"),
            "raw markup leaked: {}",
            email.html
        );
        assert!(
            !email.html.contains("<i>"),
            "raw markup leaked: {}",
            email.html
        );
        assert!(
            !email.html.contains("<script>"),
            "url broke out of href: {}",
            email.html
        );
        assert!(email.html.contains(
            r#"href="https://aula.example/a&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;""#
        ));
        // The subject is a plain-text header: it carries the values verbatim
        // (never rendered as markup) but never a line break.
        assert!(email.subject.contains(r#"<b>C</b> & "x""#));
        c.org = "Evil\r\nBcc: x@y";
        let email = build_invite_email(InviteEmailKind::CourseStudent, &c);
        assert!(!email.subject.contains('\r') && !email.subject.contains('\n'));
    }
}

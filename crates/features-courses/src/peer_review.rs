// crates/features-courses/src/peer_review.rs
//! Assignment peer-review surface.
//!
//! Renders on the assignment-detail page. Three audiences, one component:
//!   * Students see their reviewer queue (allocations assigned to them) and, per
//!     allocation, a review form (a numeric/comment scorecard).
//!   * The same student, lower on the page, sees the reviews they RECEIVED on
//!     their own submission (reviewer identity hidden when the config is
//!     anonymous).
//!   * Staff see the aggregate (every allocation, filed or not).
//!
//! Mirrors `discussions` for the list/empty/error shell, the MarkdownEditor
//! comment box, and the typed-DTO + `api::fetch_json` client pattern. The score
//! payload is intentionally free-form (`serde_json::Value`) so it can carry
//! either a single numeric score or per-rubric-criterion scores without a
//! bespoke contract.

use crate::api::{self, ApiContext, ApiError};
use design_system::{
    use_toast_sender, Badge, BadgeTone, Button, ButtonVariant, Card, CardList, EmptyState,
    MarkdownEditor, SkeletonLine, ToastLevel,
};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// DTOs (mirror crates/backend/src/handlers/peer_review.rs)
// ---------------------------------------------------------------------------

/// Mirrors the backend `ConfigDto`.
#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PeerReviewConfigDto {
    pub assignment_id: String,
    pub course_id: String,
    pub reviews_per_student: i32,
    pub rubric_id: Option<String>,
    pub anonymous: bool,
    pub due_at: Option<String>,
}

/// Mirrors the backend `AllocationDto`. `reviewer_user_id` / `author_user_id`
/// are present only when the caller is allowed to see them. `scores` is the
/// free-form score payload.
#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct AllocationDto {
    pub id: String,
    pub assignment_id: String,
    pub submission_id: String,
    pub status: String,
    #[serde(default)]
    pub reviewer_user_id: Option<String>,
    #[serde(default)]
    pub author_user_id: Option<String>,
    #[serde(default)]
    pub submitted_at: Option<String>,
    #[serde(default)]
    pub scores: Option<serde_json::Value>,
    #[serde(default)]
    pub comment_md: Option<String>,
}

/// Mirrors the backend `ReviewedSubmissionDto`: the work a reviewer has been
/// allocated. Carries NO author identity by construction — the backend never
/// sends one, so the reviewer side stays blind whatever the `anonymous` flag
/// says.
#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ReviewedSubmissionDto {
    pub submission_id: String,
    #[serde(default)]
    pub text_answer: Option<String>,
    #[serde(default)]
    pub attachment_asset_ids: Vec<String>,
    #[serde(default)]
    pub submitted_at: Option<String>,
}

#[derive(serde::Serialize)]
struct SubmitReviewBody {
    scores: serde_json::Value,
    comment_md: String,
}

// ---------------------------------------------------------------------------
// API client
// ---------------------------------------------------------------------------

/// `GET /v1/assignments/{aid}/peer-review` — the stored config, or `None` when
/// peer review has never been configured for this assignment. Staff-only.
///
/// The staff form MUST hydrate from this before it can save: the PUT is a full
/// replace, so a form still holding its mount-time defaults silently resets the
/// stored `reviews_per_student` / `anonymous`.
pub async fn fetch_config(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<Option<PeerReviewConfigDto>, ApiError> {
    api::fetch_json(
        ctx,
        "GET",
        &format!("/v1/assignments/{assignment_id}/peer-review"),
        None::<&()>,
    )
    .await
}

/// `GET /v1/assignments/{aid}/peer-review/mine` — the reviewer's own queue.
pub async fn fetch_my_queue(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<Vec<AllocationDto>, ApiError> {
    api::fetch_json(
        ctx,
        "GET",
        &format!("/v1/assignments/{assignment_id}/peer-review/mine"),
        None::<&()>,
    )
    .await
}

/// `GET /v1/assignments/{aid}/peer-review/received` — the author's received reviews.
pub async fn fetch_received(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<Vec<AllocationDto>, ApiError> {
    api::fetch_json(
        ctx,
        "GET",
        &format!("/v1/assignments/{assignment_id}/peer-review/received"),
        None::<&()>,
    )
    .await
}

/// `GET /v1/assignments/{aid}/peer-review/summary` — staff aggregate.
pub async fn fetch_summary(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<Vec<AllocationDto>, ApiError> {
    api::fetch_json(
        ctx,
        "GET",
        &format!("/v1/assignments/{assignment_id}/peer-review/summary"),
        None::<&()>,
    )
    .await
}

/// `PUT /v1/assignments/{aid}/peer-review` — staff create/replace config.
///
/// The backend REPLACES the whole row (`ON CONFLICT ... DO UPDATE SET` every
/// column) and defaults the absent members of `ConfigInput` to `None`, so the
/// fields this form does not expose — `rubric_id` and `due_at` — have to be
/// echoed back explicitly. Omitting them NULLs the rubric wiring and the review
/// deadline on every save; callers pass the values `fetch_config` returned.
pub async fn put_config(
    ctx: &ApiContext,
    assignment_id: &str,
    reviews_per_student: i32,
    anonymous: bool,
    rubric_id: Option<&str>,
    due_at: Option<&str>,
) -> Result<PeerReviewConfigDto, ApiError> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        reviews_per_student: i32,
        anonymous: bool,
        rubric_id: Option<&'a str>,
        due_at: Option<&'a str>,
    }
    api::fetch_json(
        ctx,
        "PUT",
        &format!("/v1/assignments/{assignment_id}/peer-review"),
        Some(&Body {
            reviews_per_student,
            anonymous,
            rubric_id,
            due_at,
        }),
    )
    .await
}

/// `POST /v1/assignments/{aid}/peer-review/allocate` — staff round-robin.
pub async fn allocate(
    ctx: &ApiContext,
    assignment_id: &str,
) -> Result<serde_json::Value, ApiError> {
    api::fetch_json(
        ctx,
        "POST",
        &format!("/v1/assignments/{assignment_id}/peer-review/allocate"),
        None::<&()>,
    )
    .await
}

/// `POST /v1/peer-review/allocations/{id}` — reviewer submits/updates a review.
pub async fn submit_review(
    ctx: &ApiContext,
    allocation_id: &str,
    score: f64,
    comment_md: &str,
) -> Result<AllocationDto, ApiError> {
    // A single overall numeric score keyed as "overall". Rubric-aware scoring
    // (per-criterion) is a follow-up; the backend accepts either shape.
    let scores = serde_json::json!({ "overall": score });
    api::fetch_json(
        ctx,
        "POST",
        &format!("/v1/peer-review/allocations/{allocation_id}"),
        Some(&SubmitReviewBody {
            scores,
            comment_md: comment_md.to_string(),
        }),
    )
    .await
}

/// `GET /v1/peer-review/allocations/{id}/submission` — the work this reviewer
/// was allocated. Authorized to the ASSIGNED REVIEWER only; `GET
/// /v1/submissions/{id}` would 403 them (author or course staff only).
pub async fn fetch_reviewed_submission(
    ctx: &ApiContext,
    allocation_id: &str,
) -> Result<ReviewedSubmissionDto, ApiError> {
    api::fetch_json(
        ctx,
        "GET",
        &format!("/v1/peer-review/allocations/{allocation_id}/submission"),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Mount-time defaults for the staff config form, used only when the assignment
/// has no stored config yet.
const DEFAULT_REVIEWS_PER_STUDENT: i32 = 2;
const DEFAULT_ANONYMOUS: bool = true;

/// The `(reviews_per_student, anonymous)` the staff form should show: the
/// stored config when peer review is already configured, the defaults
/// otherwise. `reviews_per_student` is clamped to the same 1..=10 range the
/// input and the backend enforce so a hand-written row can't produce a form
/// whose save is rejected.
fn config_form_seed(cfg: Option<&PeerReviewConfigDto>) -> (i32, bool) {
    match cfg {
        Some(c) => (c.reviews_per_student.clamp(1, 10), c.anonymous),
        None => (DEFAULT_REVIEWS_PER_STUDENT, DEFAULT_ANONYMOUS),
    }
}

/// The config fields the staff form never shows — `(rubric_id, due_at)` — kept
/// verbatim so the next PUT can echo them back. The PUT is a full replace, so
/// dropping them here is how a save silently clears the rubric wiring and the
/// review deadline.
fn config_passthrough(cfg: Option<&PeerReviewConfigDto>) -> (Option<String>, Option<String>) {
    match cfg {
        Some(c) => (c.rubric_id.clone(), c.due_at.clone()),
        None => (None, None),
    }
}

/// The written answer of a reviewed submission, trimmed; `None` when the
/// student turned in attachments only (or an all-whitespace body).
fn submission_text(work: &ReviewedSubmissionDto) -> Option<String> {
    let text = work.text_answer.as_deref()?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.to_string())
}

/// True when the submission read failed only because the peer-review window has
/// closed. The backend closes the READING window with the reviewing one (a 422
/// `peer_review_closed`), which is an expected end-state for every allocation on
/// the page — not something to shout at the student in a red error box.
fn is_review_window_closed(err: &ApiError) -> bool {
    match err {
        ApiError::Status(422, body) => body.contains("peer_review_closed"),
        _ => false,
    }
}

/// "Jun 14, 2026 10:39 PM" from RFC3339; the raw string when parsing fails.
fn format_ts(raw: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(raw) {
        Ok(dt) => dt.format("%b %-d, %Y %-I:%M %p").to_string(),
        Err(_) => raw.to_string(),
    }
}

/// Render markdown read-only through the shared sanitizer.
fn render_markdown(body: &str) -> Element {
    let out = crate::markdown::render_user_markdown_html(body);
    rsx! {
        div { class: "peer-review__body lesson-md", dangerous_inner_html: "{out}" }
    }
}

/// Extract a human label for the overall score from a free-form score payload.
fn score_label(scores: &Option<serde_json::Value>) -> Option<String> {
    let v = scores.as_ref()?;
    if let Some(overall) = v.get("overall").and_then(|x| x.as_f64()) {
        return Some(format!("Score: {overall}"));
    }
    // Fallback: sum any numeric values present.
    if let Some(obj) = v.as_object() {
        let total: f64 = obj.values().filter_map(|x| x.as_f64()).sum();
        if !obj.is_empty() {
            return Some(format!("Score: {total}"));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Top-level component
// ---------------------------------------------------------------------------

#[derive(Clone, Props, PartialEq)]
pub struct PeerReviewProps {
    pub assignment_id: String,
    /// Staff (course owner / teacher / TA / org-admin) configure + allocate and
    /// see the aggregate; students see their queue + received reviews.
    pub is_teacher: bool,
}

#[component]
pub fn PeerReview(props: PeerReviewProps) -> Element {
    if props.is_teacher {
        rsx! {
            StaffPeerReview { assignment_id: props.assignment_id.clone() }
        }
    } else {
        rsx! {
            StudentPeerReview { assignment_id: props.assignment_id.clone() }
        }
    }
}

// ---------------------------------------------------------------------------
// Staff: configure + allocate + aggregate
// ---------------------------------------------------------------------------

#[component]
fn StaffPeerReview(assignment_id: String) -> Element {
    let api = api::use_api();
    let mut reviews_per = use_signal(|| DEFAULT_REVIEWS_PER_STUDENT);
    let mut anonymous = use_signal(|| DEFAULT_ANONYMOUS);
    // The PUT is a full replace, so saving before the stored config has loaded
    // would overwrite `reviews_per_student` / `anonymous` with the mount-time
    // defaults. Save stays disabled until `hydrated` flips.
    let mut hydrated = use_signal(|| false);
    // Not editable here, but the PUT replaces the whole row, so they have to
    // ride along on every save or they are silently cleared.
    let mut rubric_id = use_signal(|| Option::<String>::None);
    let mut due_at = use_signal(|| Option::<String>::None);
    let mut config_error = use_signal(|| Option::<String>::None);
    let mut busy = use_signal(|| false);
    let mut toast = use_toast_sender();

    let mut config_load = use_future({
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move || {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            async move {
                match fetch_config(&api, &assignment_id).await {
                    Ok(cfg) => {
                        let (n, anon) = config_form_seed(cfg.as_ref());
                        let (rubric, due) = config_passthrough(cfg.as_ref());
                        reviews_per.set(n);
                        anonymous.set(anon);
                        rubric_id.set(rubric);
                        due_at.set(due);
                        config_error.set(None);
                        hydrated.set(true);
                    }
                    // Leave `hydrated` false: we do not know what is stored, so
                    // saving could clobber it.
                    Err(e) => config_error.set(Some(format!("{e}"))),
                }
            }
        }
    });

    let mut summary = use_resource({
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move || {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            async move { fetch_summary(&api, &assignment_id).await }
        }
    });

    let on_save_config = {
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move |_| {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            let n = *reviews_per.read();
            let anon = *anonymous.read();
            // Echoed back unchanged; the PUT replaces every column.
            let rubric = rubric_id.read().clone();
            let due = due_at.read().clone();
            busy.set(true);
            spawn(async move {
                match put_config(
                    &api,
                    &assignment_id,
                    n,
                    anon,
                    rubric.as_deref(),
                    due.as_deref(),
                )
                .await
                {
                    Ok(_) => toast.push(
                        ToastLevel::Success,
                        "Peer review enabled",
                        "Configuration saved.",
                    ),
                    Err(e) => {
                        toast.push(ToastLevel::Danger, "Couldn't save config", format!("{e}"))
                    }
                }
                busy.set(false);
            });
        }
    };

    let on_allocate = {
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move |_| {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            busy.set(true);
            spawn(async move {
                match allocate(&api, &assignment_id).await {
                    Ok(res) => {
                        let n = res
                            .get("allocations_created")
                            .and_then(|x| x.as_i64())
                            .unwrap_or(0);
                        toast.push(
                            ToastLevel::Success,
                            "Reviewers allocated",
                            format!("{n} review assignment(s) created."),
                        );
                        summary.restart();
                    }
                    Err(e) => toast.push(ToastLevel::Danger, "Allocation failed", format!("{e}")),
                }
                busy.set(false);
            });
        }
    };

    let config_error_msg = config_error.read().clone();
    let loading_config = !*hydrated.read() && config_error_msg.is_none();
    // Until the stored config is in hand, editing and saving are both locked.
    let form_locked = *busy.read() || !*hydrated.read();

    rsx! {
        div { class: "peer-review peer-review--staff motion-page",
            Card {
                div { class: "peer-review__config",
                    h3 { "Peer review" }
                    p { class: "muted",
                        "Each turned-in submission is assigned to N distinct reviewers (never the author)."
                    }
                    if let Some(err) = config_error_msg.as_ref() {
                        p { class: "error",
                            "Couldn't load the saved configuration: {err}. Saving is disabled so it isn't overwritten."
                        }
                        Button {
                            label: "Retry".to_string(),
                            variant: ButtonVariant::Secondary,
                            button_type: "button".to_string(),
                            on_click: move |_| {
                                config_error.set(None);
                                config_load.restart();
                            },
                        }
                    }
                    if loading_config {
                        p { class: "muted", "Loading the saved configuration…" }
                    }
                    label { class: "peer-review__field",
                        span { "Reviews per student" }
                        input {
                            class: "ds-input",
                            r#type: "number",
                            min: "1",
                            max: "10",
                            value: "{reviews_per}",
                            disabled: form_locked,
                            oninput: move |e| {
                                if let Ok(v) = e.value().parse::<i32>() {
                                    reviews_per.set(v.clamp(1, 10));
                                }
                            },
                        }
                    }
                    label { class: "peer-review__field peer-review__field--check",
                        input {
                            r#type: "checkbox",
                            checked: *anonymous.read(),
                            disabled: form_locked,
                            onchange: move |e| anonymous.set(e.checked()),
                        }
                        span { "Hide reviewer identity from the author (anonymous)" }
                    }
                    div { class: "peer-review__actions",
                        Button {
                            label: "Save configuration".to_string(),
                            variant: ButtonVariant::Primary,
                            button_type: "button".to_string(),
                            disabled: form_locked,
                            on_click: on_save_config,
                        }
                        Button {
                            label: "Allocate reviewers".to_string(),
                            variant: ButtonVariant::Secondary,
                            button_type: "button".to_string(),
                            disabled: *busy.read(),
                            on_click: on_allocate,
                        }
                    }
                }
            }

            h3 { class: "peer-review__section-title", "Allocation summary" }
            match &*summary.read_unchecked() {
                Some(Ok(items)) if items.is_empty() => rsx! {
                    EmptyState {
                        title: "No allocations yet".to_string(),
                        description: "Save a configuration, then click \"Allocate reviewers\" once submissions are in.".to_string(),
                    }
                },
                Some(Ok(items)) => rsx! {
                    CardList {
                        for a in items.iter() {
                            StaffAllocationRow { key: "{a.id}", alloc: a.clone() }
                        }
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "system-state system-state--error", "Couldn't load summary: {e}" }
                },
                None => rsx! {
                    div { class: "system-state system-state--loading",
                        SkeletonLine { width: "70%".to_string() }
                        SkeletonLine { width: "90%".to_string() }
                    }
                },
            }
        }
    }
}

#[component]
fn StaffAllocationRow(alloc: AllocationDto) -> Element {
    let reviewer = alloc
        .reviewer_user_id
        .as_ref()
        .map(|s| s.chars().take(8).collect::<String>())
        .unwrap_or_else(|| "—".to_string());
    let author = alloc
        .author_user_id
        .as_ref()
        .map(|s| s.chars().take(8).collect::<String>())
        .unwrap_or_else(|| "—".to_string());
    let submitted = alloc.status == "submitted";
    let score = score_label(&alloc.scores);

    rsx! {
        li { key: "{alloc.id}", class: "peer-review-row",
            Card {
                div { class: "peer-review-row__head",
                    span { class: "peer-review-row__pair", "{reviewer} → {author}" }
                    if submitted {
                        Badge { label: "Reviewed".to_string(), tone: BadgeTone::Success }
                    } else {
                        Badge { label: "Pending".to_string(), tone: BadgeTone::Neutral }
                    }
                }
                if let Some(score) = score {
                    p { class: "peer-review-row__score", "{score}" }
                }
                if let Some(comment) = alloc.comment_md.as_ref().filter(|c| !c.is_empty()) {
                    { render_markdown(comment) }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Student: reviewer queue + received reviews
// ---------------------------------------------------------------------------

#[component]
fn StudentPeerReview(assignment_id: String) -> Element {
    let api = api::use_api();

    let mut queue = use_resource({
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move || {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            async move { fetch_my_queue(&api, &assignment_id).await }
        }
    });
    let received = use_resource({
        let api = api.clone();
        let assignment_id = assignment_id.clone();
        move || {
            let api = api.clone();
            let assignment_id = assignment_id.clone();
            async move { fetch_received(&api, &assignment_id).await }
        }
    });

    rsx! {
        div { class: "peer-review peer-review--student motion-page",
            h3 { class: "peer-review__section-title", "Reviews to complete" }
            match &*queue.read_unchecked() {
                Some(Ok(items)) if items.is_empty() => rsx! {
                    EmptyState {
                        title: "Nothing to review".to_string(),
                        description: "You'll see peer submissions here once your teacher allocates reviewers.".to_string(),
                    }
                },
                Some(Ok(items)) => rsx! {
                    CardList {
                        for a in items.iter() {
                            ReviewerQueueItem {
                                key: "{a.id}",
                                api: api.clone(),
                                alloc: a.clone(),
                                on_submitted: move |_| queue.restart(),
                            }
                        }
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "system-state system-state--error", "Couldn't load your queue: {e}" }
                },
                None => rsx! {
                    div { class: "system-state system-state--loading",
                        SkeletonLine { width: "70%".to_string() }
                        SkeletonLine { width: "90%".to_string() }
                    }
                },
            }

            h3 { class: "peer-review__section-title", "Reviews you received" }
            match &*received.read_unchecked() {
                Some(Ok(items)) if items.is_empty() => rsx! {
                    p { class: "muted", "No peer reviews of your work yet." }
                },
                Some(Ok(items)) => rsx! {
                    CardList {
                        for a in items.iter() {
                            ReceivedReviewItem { key: "{a.id}", alloc: a.clone() }
                        }
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "system-state system-state--error", "Couldn't load received reviews: {e}" }
                },
                None => rsx! {
                    div { class: "system-state system-state--loading",
                        SkeletonLine { width: "80%".to_string() }
                    }
                },
            }
        }
    }
}

#[derive(Clone, Props, PartialEq)]
struct ReviewerQueueItemProps {
    api: ApiContext,
    alloc: AllocationDto,
    on_submitted: EventHandler<()>,
}

#[component]
fn ReviewerQueueItem(props: ReviewerQueueItemProps) -> Element {
    let api = props.api.clone();
    let alloc = props.alloc.clone();
    let on_submitted = props.on_submitted;
    let already = alloc.status == "submitted";

    // Seed the form from any prior review so a reviewer can revise.
    let seed_score = alloc
        .scores
        .as_ref()
        .and_then(|v| v.get("overall"))
        .and_then(|x| x.as_f64())
        .unwrap_or(0.0);
    let mut score = use_signal(|| seed_score);
    let mut comment = use_signal(|| alloc.comment_md.clone().unwrap_or_default());
    let mut submitting = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut toast = use_toast_sender();

    // The work under review. It cannot come from `GET /v1/submissions/{id}`
    // (that authorizes the author or course staff only), so it comes from the
    // peer-review-scoped read, authorized to THIS reviewer's allocation.
    let work = use_resource({
        let api = api.clone();
        let allocation_id = alloc.id.clone();
        move || {
            let api = api.clone();
            let allocation_id = allocation_id.clone();
            async move { fetch_reviewed_submission(&api, &allocation_id).await }
        }
    });

    let on_submit = {
        let api = api.clone();
        let allocation_id = alloc.id.clone();
        move |_| {
            let api = api.clone();
            let allocation_id = allocation_id.clone();
            let score_value = *score.read();
            let comment_value = comment.read().trim().to_string();
            if comment_value.chars().count() > 10_000 {
                error.set(Some("Comment must be 10,000 characters or fewer.".into()));
                return;
            }
            error.set(None);
            submitting.set(true);
            spawn(async move {
                match submit_review(&api, &allocation_id, score_value, &comment_value).await {
                    Ok(_) => {
                        toast.push(
                            ToastLevel::Success,
                            "Review submitted",
                            "Thanks for your feedback.",
                        );
                        on_submitted.call(());
                    }
                    Err(e) => {
                        let msg = format!("{e}");
                        toast.push(ToastLevel::Danger, "Couldn't submit review", msg.clone());
                        error.set(Some(msg));
                    }
                }
                submitting.set(false);
            });
        }
    };

    let sub_short: String = alloc.submission_id.chars().take(8).collect();

    rsx! {
        li { key: "{alloc.id}", class: "peer-review-row",
            Card {
                div { class: "peer-review-row__head",
                    span { class: "peer-review-row__pair", "Submission {sub_short}" }
                    if already {
                        Badge { label: "Reviewed".to_string(), tone: BadgeTone::Success }
                    } else {
                        Badge { label: "To do".to_string(), tone: BadgeTone::Warning }
                    }
                }
                // Rendered inline. The old "Open the submission" anchor pointed
                // at `/submissions/{id}`, a route that does not exist (it fell
                // through to the not-found catch-all), and even a real route
                // would 403 a peer.
                match &*work.read_unchecked() {
                    Some(Ok(sub)) => rsx! {
                        ReviewedWorkBody { work: sub.clone() }
                    },
                    Some(Err(e)) if is_review_window_closed(e) => rsx! {
                        p { class: "muted", "Peer review has closed for this assignment." }
                    },
                    Some(Err(e)) => rsx! {
                        div { class: "system-state system-state--error",
                            "Couldn't load the submission: {e}"
                        }
                    },
                    None => rsx! {
                        div { class: "system-state system-state--loading",
                            SkeletonLine { width: "90%".to_string() }
                        }
                    },
                }
                label { class: "peer-review__field",
                    span { "Overall score" }
                    input {
                        class: "ds-input",
                        r#type: "number",
                        min: "0",
                        step: "0.5",
                        value: "{score}",
                        disabled: *submitting.read(),
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse::<f64>() {
                                score.set(v.max(0.0));
                            }
                        },
                    }
                }
                MarkdownEditor {
                    value: comment.read().clone(),
                    disabled: *submitting.read(),
                    on_change: move |v: String| comment.set(v),
                }
                if let Some(err) = error.read().as_ref() {
                    p { class: "error", "{err}" }
                }
                div { class: "peer-review__actions",
                    Button {
                        label: if already { "Update review".to_string() } else { "Submit review".to_string() },
                        variant: ButtonVariant::Primary,
                        button_type: "button".to_string(),
                        disabled: *submitting.read(),
                        on_click: on_submit,
                    }
                }
            }
        }
    }
}

/// The allocated submission, rendered inline in the reviewer queue. The payload
/// carries no author identity at all, so nothing here can leak one whichever way
/// the config's `anonymous` flag is set.
#[component]
fn ReviewedWorkBody(work: ReviewedSubmissionDto) -> Element {
    let when = work.submitted_at.as_deref().map(format_ts);
    let text = submission_text(&work);
    let has_text = text.is_some();
    let attachments = work.attachment_asset_ids.len();

    rsx! {
        div { class: "peer-review-row__work",
            if let Some(when) = when {
                p { class: "peer-review-row__meta muted", "Submitted {when}" }
            }
            if let Some(text) = text.as_ref() {
                { render_markdown(text) }
            }
            if !has_text {
                p { class: "muted", "This submission has no written answer." }
            }
            if attachments > 0 {
                p { class: "muted",
                    "{attachments} file attachment(s) — attachments aren't available to peer reviewers."
                }
            }
        }
    }
}

#[component]
fn ReceivedReviewItem(alloc: AllocationDto) -> Element {
    let reviewer = match alloc.reviewer_user_id.as_ref() {
        Some(id) => id.chars().take(8).collect::<String>(),
        None => "Anonymous reviewer".to_string(),
    };
    let when = alloc
        .submitted_at
        .as_ref()
        .map(|s| format_ts(s))
        .unwrap_or_default();
    let score = score_label(&alloc.scores);

    rsx! {
        li { key: "{alloc.id}", class: "peer-review-row",
            Card {
                div { class: "peer-review-row__meta muted",
                    span { "{reviewer}" }
                    if !when.is_empty() {
                        span { " • " }
                        span { "{when}" }
                    }
                }
                if let Some(score) = score {
                    p { class: "peer-review-row__score", "{score}" }
                }
                if let Some(comment) = alloc.comment_md.as_ref().filter(|c| !c.is_empty()) {
                    { render_markdown(comment) }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_label_reads_overall() {
        let v = Some(serde_json::json!({ "overall": 8.5 }));
        assert_eq!(score_label(&v), Some("Score: 8.5".to_string()));
    }

    #[test]
    fn score_label_sums_criteria() {
        let v = Some(serde_json::json!({ "a": 3, "b": 4 }));
        assert_eq!(score_label(&v), Some("Score: 7".to_string()));
    }

    #[test]
    fn score_label_none_when_empty() {
        assert_eq!(score_label(&None), None);
        assert_eq!(score_label(&Some(serde_json::json!({}))), None);
    }

    #[test]
    fn format_ts_falls_back_on_bad_input() {
        assert_eq!(format_ts("not-a-date"), "not-a-date");
        assert_ne!(format_ts("2026-06-14T10:00:00Z"), "2026-06-14T10:00:00Z");
    }

    fn config(reviews_per_student: i32, anonymous: bool) -> PeerReviewConfigDto {
        PeerReviewConfigDto {
            assignment_id: "a".into(),
            course_id: "c".into(),
            reviews_per_student,
            rubric_id: None,
            anonymous,
            due_at: None,
        }
    }

    #[test]
    fn config_form_seed_uses_defaults_when_unconfigured() {
        assert_eq!(
            config_form_seed(None),
            (DEFAULT_REVIEWS_PER_STUDENT, DEFAULT_ANONYMOUS)
        );
    }

    #[test]
    fn config_form_seed_hydrates_from_stored_config() {
        // The whole point of the GET: a stored `anonymous: false` must survive
        // into the form, or the next save silently flips it back to the default.
        assert_eq!(config_form_seed(Some(&config(4, false))), (4, false));
    }

    #[test]
    fn config_form_seed_clamps_to_the_accepted_range() {
        assert_eq!(config_form_seed(Some(&config(0, true))), (1, true));
        assert_eq!(config_form_seed(Some(&config(99, true))), (10, true));
    }

    /// The PUT replaces the whole row, so the two fields the form never shows
    /// have to survive the round trip; losing them here is how a save wipes the
    /// rubric wiring and the peer-review deadline.
    #[test]
    fn config_passthrough_carries_the_fields_the_form_cannot_edit() {
        assert_eq!(config_passthrough(None), (None, None));
        let mut stored = config(2, true);
        stored.rubric_id = Some("rub-1".into());
        stored.due_at = Some("2026-06-20T23:59:00Z".into());
        assert_eq!(
            config_passthrough(Some(&stored)),
            (
                Some("rub-1".to_string()),
                Some("2026-06-20T23:59:00Z".to_string())
            )
        );
    }

    fn work(text_answer: Option<&str>) -> ReviewedSubmissionDto {
        ReviewedSubmissionDto {
            submission_id: "s".into(),
            text_answer: text_answer.map(str::to_string),
            attachment_asset_ids: Vec::new(),
            submitted_at: None,
        }
    }

    #[test]
    fn closed_review_window_is_not_reported_as_a_failure() {
        let closed = ApiError::Status(422, "validation: peer_review_closed".into());
        let missing = ApiError::Status(404, String::new());
        let offline = ApiError::Network("down".into());
        assert!(is_review_window_closed(&closed));
        assert!(!is_review_window_closed(&missing));
        assert!(!is_review_window_closed(&offline));
    }

    #[test]
    fn submission_text_trims_and_drops_empty_bodies() {
        assert_eq!(
            submission_text(&work(Some("  hello  "))),
            Some("hello".to_string())
        );
        assert_eq!(submission_text(&work(Some("   \n "))), None);
        assert_eq!(submission_text(&work(None)), None);
    }
}

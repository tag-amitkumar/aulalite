// crates/features-courses/src/live_room_view.rs
//! Student watch UI. Picks WebRTC (WHEP) or HLS based on transport_mode.
//! The shared browser/native view owns WHEP/HLS attachment, a reconnecting room
//! socket, chat/presence/hands/polls/breakouts, and collaborative whiteboard
//! state. `LiveRoomSession` provides route-level media teardown ownership.

use crate::live_room_chat::{ChatMessage, LiveRoomChat};
use crate::live_room_hand_raise::{HandRaiseEntry, LiveRoomHandRaise};
use crate::live_room_presence::{LiveRoomPresence, PresenceParticipant};
use design_system::{Badge, BadgeTone, Button, ButtonSize, ButtonVariant};
use dioxus::prelude::*;

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    #[wasm_bindgen(
        js_namespace = ["aula", "features"],
        js_name = attachHls,
        catch
    )]
    async fn attach_hls(
        video_id: &str,
        source: &str,
    ) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "features"], js_name = detachHls)]
    fn detach_hls(video_id: &str);

    // `catch` on both: a page still running an older feature-loader.js lacks
    // them, and a missing warm-up must never break the join.
    #[wasm_bindgen(js_namespace = ["aula", "features"], js_name = prewarmHls, catch)]
    fn prewarm_hls(video_id: &str, source: &str) -> Result<(), wasm_bindgen::JsValue>;

    #[wasm_bindgen(js_namespace = ["aula", "features"], js_name = cancelHlsPrewarm, catch)]
    fn cancel_hls_prewarm(video_id: &str) -> Result<(), wasm_bindgen::JsValue>;
}

// ---------------------------------------------------------------------------
// Tabbed-stage + dock UI state (cross-target; renders under SSR)
// ---------------------------------------------------------------------------

/// Which surface fills the stage. Default = Camera. (For students, "Camera" is
/// the teacher's main feed; there is no self-publish.)
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StageTab {
    Camera,
    Screen,
    Whiteboard,
    /// Teacher feed and whiteboard side by side in one frame. Students working
    /// along with a board explanation otherwise have to flip tabs and lose sight
    /// of whichever one they are not looking at.
    Split,
}

impl StageTab {
    /// Whether the camera/main-feed surface is on screen for this tab. The feed
    /// shares the stage with the whiteboard in `Split`.
    fn shows_camera(self) -> bool {
        matches!(self, StageTab::Camera | StageTab::Split)
    }

    /// Whether the whiteboard surface is mounted for this tab.
    fn shows_whiteboard(self) -> bool {
        matches!(self, StageTab::Whiteboard | StageTab::Split)
    }
}

/// Which right-rail dock panel is active. (Students have no Breakout panel; the
/// variant is shared with the teacher view but never selected here.)
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DockTab {
    Chat,
    People,
    Hands,
    Breakout,
}

// ---------------------------------------------------------------------------
// State shared across sidebars
// ---------------------------------------------------------------------------

/// Maximum chat messages retained client-side. A long class would otherwise
/// grow the buffer without bound (every neighbouring collection — reactions,
/// cursors, strokes — is already capped) and every socket event re-clones the
/// whole `LiveRoomState` on render. Oldest messages are dropped first.
pub const MAX_CHAT_MESSAGES: usize = 500;

/// Drop the oldest chat messages once the buffer exceeds [`MAX_CHAT_MESSAGES`].
/// Pure so the cap is unit-testable on host.
pub fn trim_chat_messages(messages: &mut Vec<ChatMessage>) {
    let len = messages.len();
    if len > MAX_CHAT_MESSAGES {
        messages.drain(..len - MAX_CHAT_MESSAGES);
    }
}

/// State driving the live-room sidebars (chat / presence / hand-raise) plus
/// the inline toasts (`banner`, `command_error`). Made public so SSR tests
/// can seed state and render `LiveRoomSidebars` directly.
#[derive(Clone, Default, PartialEq)]
pub struct LiveRoomState {
    pub messages: Vec<ChatMessage>,
    pub presence_count: u32,
    pub participants: Option<Vec<PresenceParticipant>>,
    pub queue: Vec<HandRaiseEntry>,
    pub my_hand_raised: bool,
    pub is_teacher: bool,
    pub whiteboard: crate::live_room_whiteboard::WhiteboardState,
    /// Last server-side command failure reason, surfaced as a
    /// `.system-state--error` toast. `None` clears the toast.
    pub command_error: Option<String>,
    /// Set when the teacher ends the class. The stage swaps to a "session
    /// has ended" panel and the socket stops reconnecting.
    pub session_ended: bool,
    /// In-flight floating emoji reactions (capped; see `live_room_reactions`).
    pub reactions: Vec<crate::live_room_reactions::FloatingReaction>,
    /// Monotonic sequence backing the stable keys of `reactions`.
    pub reaction_seq: u64,
    /// Live per-user whiteboard cursors (ephemeral, not persisted).
    pub cursors: Vec<crate::live_room_whiteboard::RemoteCursor>,
    /// Whether the teacher has opened the whiteboard for student drawing.
    pub draw_open: bool,
    /// Active in-class poll (ephemeral, broker-driven; see `live_room_polls`).
    pub polls: crate::live_room_polls::PollClientState,
    /// Live breakout-room state (ephemeral, broker-driven). Drives the student
    /// banner + the WHEP re-subscribe on assignment / close.
    pub breakout: crate::breakout_rooms::BreakoutClientState,
    /// The main-room WHEP URL this client subscribes to by default. Seeded at
    /// mount from the join response so a breakout close can re-attach the main
    /// feed. Empty when unavailable (HLS / SSR).
    pub main_url: String,
    /// Authoritative auto-end deadline (RFC3339), as last stated by the server.
    /// Seeded from the join response and replaced by `SessionEndsAt`.
    /// `None` = this class never auto-ends, and the room shows no countdown.
    pub auto_end_at: Option<String>,
    /// Minutes staff have already added to this session. Drives the "extended
    /// by" hint and gates the Extend control at the per-session ceiling.
    pub extended_minutes: i32,
    /// Seconds the server said were left when it sent `SessionEndingSoon`.
    /// `Some` shows the end-of-class warning banner; `SessionEndsAt` (an
    /// extend) and `SessionEnded` both clear it.
    pub end_warning_seconds: Option<i64>,
}

// ---------------------------------------------------------------------------
// Props
// ---------------------------------------------------------------------------

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomViewProps {
    pub session_id: String,
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
    /// HLS URLs used only when the WebRTC peer connection fails to connect.
    #[props(default)]
    pub hls_main_url: Option<String>,
    #[props(default)]
    pub hls_screen_url: Option<String>,
    /// ICE servers the backend issued on join (STUN default plus TURN when one
    /// is configured). Optional: when the mounting shell does not forward it,
    /// the route-provided [`crate::live_room_whep::SessionIceServers`] context
    /// is used instead, and an empty list keeps the STUN-only defaults.
    #[props(default)]
    pub ice_servers: Vec<crate::live_room_whep::IceServerConfig>,
    /// End-of-class control from the join response (`auto_end_at` +
    /// `extended_minutes`). Optional for the same reason as `ice_servers`: the
    /// shell between the route and this view does not forward it, so the
    /// route-provided [`crate::live_room_session::SessionEndControl`] context
    /// is the normal source and this prop is the explicit override.
    /// Absent on both = no deadline = no countdown.
    #[props(default)]
    pub end_control: Option<crate::live_room_session::SessionEndControl>,
}

/// Pick the ICE list every peer in this view should be built with: the explicit
/// prop when the mounting shell supplied one, otherwise the route-provided
/// context, otherwise empty (= unchanged STUN-only behaviour).
///
/// Pure so the precedence is unit-testable without a Dioxus runtime.
fn pick_ice_servers(
    from_props: &[crate::live_room_whep::IceServerConfig],
    from_context: Option<crate::live_room_whep::SessionIceServers>,
) -> Vec<crate::live_room_whep::IceServerConfig> {
    if !from_props.is_empty() {
        return from_props.to_vec();
    }
    from_context.map(|ctx| ctx.0).unwrap_or_default()
}

/// Pick the end-of-class control this room renders: the explicit prop when the
/// mounting shell supplied one, otherwise the route-provided context,
/// otherwise the default (no deadline, never extended).
///
/// Pure so the precedence — and the "absent everywhere means no countdown"
/// fallback older shells rely on — is unit-testable without a Dioxus runtime.
fn pick_end_control(
    from_props: Option<crate::live_room_session::SessionEndControl>,
    from_context: Option<crate::live_room_session::SessionEndControl>,
) -> crate::live_room_session::SessionEndControl {
    from_props.or(from_context).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Root component
// ---------------------------------------------------------------------------

pub fn LiveRoomView(props: LiveRoomViewProps) -> Element {
    // End-of-class control from the join response. Resolved BEFORE the state
    // signal so the deadline can seed the signal's initial value: the header
    // countdown is then correct on the very first paint, with no extra render
    // and no write-during-render. `try_consume_context` is not a hook, so
    // calling it here does not disturb hook order.
    let end_control = pick_end_control(
        props.end_control.clone(),
        try_consume_context::<crate::live_room_session::SessionEndControl>(),
    );

    let state = use_signal(move || LiveRoomState {
        auto_end_at: end_control.auto_end_at.clone(),
        extended_minutes: end_control.extended_minutes,
        ..LiveRoomState::default()
    });

    // Tabbed-stage UI state. Default surface = Camera. PiP starts visible.
    let mut stage_tab = use_signal(|| StageTab::Camera);
    let pip_hidden = use_signal(|| false);

    // Right-rail dock state.
    let dock_tab = use_signal(|| DockTab::Chat);
    let mut dock_collapsed = use_signal(|| false);
    let chat_seen = use_signal(|| 0usize);

    // The Screen tab is enabled only when a screen feed exists AND we're on the
    // WebRTC transport. HLS is a single-feed fallback: `render_hls` emits only a
    // Camera surface (no #live-room-screen-video), so a clickable Screen tab
    // would blank the stage. Gating on webrtc keeps the Screen tab disabled for
    // HLS. The render-time `active` resolution in `render_webrtc` already maps
    // Screen->Camera when no screen feed is present, so the shown surface and
    // `aria-selected` never disagree (props.screen_url is fixed per mount here).
    // Previously also required `transport_mode == "webrtc"`, because only the
    // WebRTC path rendered a screen surface — which left every HLS viewer with a
    // permanently disabled Screen tab and no way to see a shared screen. The HLS
    // path now mounts and attaches its own screen feed, so the transport no
    // longer decides whether the screen exists; the session's screen_url does.
    let screen_present = !props.screen_url.clone().unwrap_or_default().is_empty();

    // Bring the shared screen to the front when it starts, and hand the stage
    // back to the camera when it stops.
    //
    // The stage defaulted to Camera and nothing ever moved it, so a teacher
    // could share their screen and every student carried on staring at the
    // camera surface — the share was arriving and decoding, just on a tab
    // nobody had been told to click. That is worse when the teacher's camera
    // is off, because the surface the student is looking at is then simply
    // blank. Every other conferencing tool promotes a share automatically, and
    // students expect the same.
    //
    // Only the transition is acted on, never the steady state, so a student who
    // deliberately switches back to Camera mid-share stays there.
    //
    // Liveness is decided by the screen element actually carrying pixels, NOT by
    // `screen_url` being non-empty. The server hands back a screen URL for every
    // session that HAS a screen path, whether or not a teacher is publishing to
    // it, so keying off the URL promoted an empty Screen surface the moment a
    // student arrived — they never saw the camera at all. `videoWidth > 0` is
    // only true once frames are decoding, which is exactly the condition that
    // should take over the stage.
    #[cfg(target_arch = "wasm32")]
    {
        let mut stage_tab = stage_tab;
        let was_live: std::rc::Rc<std::cell::Cell<bool>> =
            use_hook(|| std::rc::Rc::new(std::cell::Cell::new(false)));
        use_effect(move || {
            if !screen_present {
                // No screen path at all: make sure a previous share can't leave
                // the student stranded on a dead tab.
                if was_live.get() {
                    was_live.set(false);
                    stage_tab.set(StageTab::Camera);
                }
                return;
            }
            let was_live = was_live.clone();
            wasm_bindgen_futures::spawn_local(async move {
                // Playback position at the previous tick, and how many ticks
                // it has stood still since.
                let mut last_time = -1.0_f64;
                let mut still_ticks = 0u32;
                loop {
                    gloo_timers::future::TimeoutFuture::new(1_000).await;
                    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
                        return;
                    };
                    let Some(el) = doc.get_element_by_id("live-room-screen-video") else {
                        // Element unmounted — the room is gone; stop polling.
                        return;
                    };
                    use wasm_bindgen::JsCast;
                    let Some(video) = el.dyn_ref::<web_sys::HtmlVideoElement>() else {
                        continue;
                    };
                    // Decoded frames alone do not mean a share is running: an
                    // HLS viewer keeps the share's last frame (`videoWidth`
                    // stays > 0) after the teacher stops, so the student was
                    // left on a frozen screen instead of being handed back to
                    // the camera. Also require playback to be advancing. A
                    // pause the student chose is not a stop, and 5 still
                    // seconds ride out ordinary rebuffering.
                    let now = video.current_time();
                    if video.paused() || now > last_time {
                        still_ticks = 0;
                    } else {
                        still_ticks += 1;
                    }
                    last_time = now;
                    let live = video.video_width() > 0 && still_ticks < 5;
                    if live != was_live.get() {
                        was_live.set(live);
                        stage_tab.set(if live {
                            StageTab::Screen
                        } else {
                            StageTab::Camera
                        });
                    }
                }
            });
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Host/SSR render: no DOM to poll, and no stage to promote.
        let _ = screen_present;
    }

    // Auto-expand the dock when a command error arrives so the toast is seen.
    {
        let state = state;
        let mut dock_collapsed = dock_collapsed;
        use_effect(move || {
            if state.read().command_error.is_some() && *dock_collapsed.peek() {
                dock_collapsed.set(false);
            }
        });
    }

    // Seed the main-room WHEP URL once so a breakout close can re-attach the
    // main feed (the breakout assignment carries its own whep_url). Done in a
    // mount-only effect so a later state mutation doesn't clobber it.
    {
        let main_url_seed = props.main_url.clone().unwrap_or_default();
        let mut state_seed = state;
        use_effect(move || {
            if state_seed.read().main_url != main_url_seed {
                state_seed.write().main_url = main_url_seed.clone();
            }
        });
    }

    // Signed-in user's id (sub claim) for per-author whiteboard undo/redo +
    // cursor self-filter. Read from the ApiContext token; empty if unavailable
    // (SSR/tests) via try_consume_context, in which case the whiteboard falls
    // back to the global path.
    let local_user_id = try_consume_context::<Signal<crate::api::ApiContext>>()
        .map(|sig| {
            crate::live_room_whiteboard::user_id_from_jwt(&sig.read().id_token).unwrap_or_default()
        })
        .unwrap_or_default();

    // ICE servers the backend issued on join. Threaded into every peer this
    // view builds (main / screen / promoted-student WHEP, plus the student's
    // own audio WHIP) so a configured TURN relay is actually used instead of
    // being silently dropped. Empty = STUN-only defaults, as before.
    let ice_servers = pick_ice_servers(
        &props.ice_servers,
        try_consume_context::<crate::live_room_whep::SessionIceServers>(),
    );
    // The browser WHIP/WHEP peers also read a thread-local registry (shared
    // with the teacher broadcast path), and the wasm-only
    // `live_room_session::subscribe_student` retry helper goes through it.
    // Install once per mount so that path picks the list up too.
    {
        let installed = ice_servers.clone();
        use_hook(move || {
            // Only when non-empty. The registry is browser-wide and shared with
            // the teacher broadcast path, so writing an empty list here would
            // blank a list someone else already installed — the same guard the
            // promoted-student audio publisher uses.
            if !installed.is_empty() {
                crate::live_room_whip::set_ice_servers(installed);
            }
        });
    }

    // Holds the WhipPublisher for the current promotion, so Demoted can close()
    // it (releases the mic capture + tears down the WHIP PeerConnection).
    let publisher: Signal<Option<crate::live_room_whip::WhipPublisher>> = use_signal(|| None);

    // Inline banner for transient WebSocket-side notifications
    // (RateLimited / Error). Auto-clears after a few seconds.
    let banner: Signal<Option<String>> = use_signal(|| None);

    // Establish the persistent WebSocket on browser and native WebView targets.
    let socket = use_persistent_socket(
        props.session_id.clone(),
        props.viewer_jwt.clone().unwrap_or_default(),
        local_user_id.clone(),
        state,
        publisher,
        banner,
        ice_servers.clone(),
    );

    // Build renderer-neutral socket actions.
    let on_send = {
        let socket = socket.clone();
        move |body: String| {
            let payload = serde_json::json!({"type": "chat", "body": body}).to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    let on_delete = {
        let socket = socket.clone();
        move |id: String| {
            let payload =
                serde_json::json!({"type": "delete_message", "message_id": id}).to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    let on_raise = {
        let socket = socket.clone();
        let mut state_raise = state;
        move |raise: bool| {
            // Optimistic local flip so the control can toggle back to "Lower
            // hand". The server echo (`HandRaiseChanged` for this user id)
            // reconciles it, including a teacher-side dismiss.
            state_raise.write().my_hand_raised = raise;
            let payload = serde_json::json!({"type": "hand_raise", "raise": raise}).to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    let on_whiteboard_stroke = {
        let socket = socket.clone();
        move |stroke: crate::live_room_whiteboard::WhiteboardStroke| {
            let payload = serde_json::json!({
                "type": "whiteboard_stroke",
                "stroke": stroke,
            })
            .to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    let on_whiteboard_clear = {
        let socket = socket.clone();
        move |_| {
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(r#"{"type":"whiteboard_clear"}"#);
            }
        }
    };

    let on_whiteboard_cursor = {
        let socket = socket.clone();
        move |(x, y): (f32, f32)| {
            let payload =
                serde_json::json!({"type": "whiteboard_cursor", "x": x, "y": y}).to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    let on_react = {
        let socket = socket.clone();
        move |emoji: String| {
            let payload = serde_json::json!({"type": "reaction", "emoji": emoji}).to_string();
            if let Some(s) = socket.borrow().as_ref() {
                let _ = s.send_text(&payload);
            }
        }
    };

    // Cast a vote in the active poll: optimistically record the local vote
    // (disables the buttons immediately) and send `poll_vote` to the server,
    // which dedupes and broadcasts the authoritative tally back to everyone.
    let on_poll_vote = {
        #[cfg(target_arch = "wasm32")]
        let socket = socket.clone();
        let mut state = state;
        move |option_index: usize| {
            let poll_id = state
                .read()
                .polls
                .active
                .as_ref()
                .map(|p| p.poll_id.clone());
            // Record local vote; bail if it was rejected (already voted/ended).
            let recorded = state.write().polls.record_local_vote(option_index);
            if recorded {
                if let Some(poll_id) = poll_id {
                    let payload = serde_json::json!({
                        "type": "poll_vote",
                        "poll_id": poll_id,
                        "option_index": option_index,
                    })
                    .to_string();
                    if let Some(s) = socket.borrow().as_ref() {
                        let _ = s.send_text(&payload);
                    }
                }
            }
        }
    };

    // Students don't accept/demote — these are teacher-only actions; no-op here.
    let on_accept = move |_uid: String| {};
    let on_demote = move |_uid: String| {};

    let video_body = match props.transport_mode.as_str() {
        "webrtc" => render_webrtc(&props, stage_tab, pip_hidden, ice_servers),
        "hls" => render_hls(&props, stage_tab),
        other => rsx! { div { class: "form-error", "Unknown transport mode: {other}" } },
    };

    // Transient WebSocket-side notifications (Error / RateLimited).
    let banner_body: Element = match banner.read().as_ref() {
        Some(msg) => {
            let msg = msg.clone();
            rsx! {
                div { class: "live-room-banner live-room-banner--warn", "{msg}" }
            }
        }
        None => rsx! {},
    };

    let session_ended = state.read().session_ended;

    // End-of-class state for this render. Both collapse to "nothing to show"
    // once the class has actually ended — `SessionEnded` is the terminal state
    // and owns the stage from that point on.
    let auto_end_at = if session_ended {
        None
    } else {
        state.read().auto_end_at.clone()
    };
    let end_warning_seconds = if session_ended {
        None
    } else {
        state.read().end_warning_seconds
    };
    let extended_minutes = state.read().extended_minutes;
    // Camera + Board gives the board a different width than the Whiteboard tab;
    // part of the board's remount key below.
    let board_in_split = *stage_tab.read() == StageTab::Split;

    rsx! {
        div { class: if dock_collapsed() { "live-room-view live-room-view--dock-collapsed" } else { "live-room-view" },
            div { class: "live-room-status-row",
                if session_ended {
                    Badge {
                        label: "Ended".to_string(),
                        tone: BadgeTone::Neutral,
                    }
                } else {
                    Badge {
                        label: "\u{25cf} LIVE".to_string(),
                        tone: BadgeTone::Live,
                    }
                    // The backend records every session path to MinIO, so the
                    // class is always being recorded while live — surface it so
                    // participants know (and it appears in Recordings afterward).
                    span {
                        class: "live-rec-badge",
                        title: "This session is being recorded",
                        "\u{25cf} REC"
                    }
                    // Countdown to the server's auto-end deadline. Renders
                    // nothing at all when the session has no deadline.
                    SessionCountdown { auto_end_at }
                }
            }

            // End-of-class warning. Prominent, but deliberately non-blocking:
            // it sits in the flow above the stage, so video, chat and every
            // control stay usable while it is up.
            if let Some(seconds_remaining) = end_warning_seconds {
                SessionEndWarning {
                    session_id: props.session_id.clone(),
                    seconds_remaining,
                    extended_minutes,
                }
            }

            if !session_ended {
                {banner_body}
            }

            // Breakout banner — visible only while breakouts are open. Tells the
            // student whether they've been moved to a named sub-room (their feed
            // follows automatically via the WHEP re-subscribe) or are waiting in
            // the main room for an assignment.
            if !session_ended {
                crate::breakout_rooms::BreakoutBanner {
                    state: state.read().breakout.clone(),
                }
            }

            // Main video area
            if session_ended {
                div { class: "live-room-video-area live-room-stage live-room-stage--ended",
                    div { class: "live-room-ended",
                        h3 { class: "live-room-ended-title", "This session has ended" }
                        p { class: "live-room-ended-copy",
                            "Thanks for joining. A recording will appear in the course's recordings page once processing finishes."
                        }
                    }
                }
            } else {
                div { class: "live-room-video-area live-room-stage live-stage live-stage--tabbed",
                    nav {
                        class: "live-stage-tabs",
                        role: "tablist",
                        "aria-label": "Stage view",
                        button {
                            r#type: "button",
                            role: "tab",
                            id: "stage-tab-camera",
                            "aria-controls": "stage-panel-camera",
                            class: if *stage_tab.read() == StageTab::Camera || (!screen_present && *stage_tab.read() == StageTab::Screen) { "live-stage-tab live-stage-tab--active" } else { "live-stage-tab" },
                            "aria-selected": (*stage_tab.read() == StageTab::Camera || (!screen_present && *stage_tab.read() == StageTab::Screen)).to_string(),
                            onclick: move |_| { stage_tab.set(StageTab::Camera); },
                            "Camera"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            id: "stage-tab-screen",
                            "aria-controls": "stage-panel-screen",
                            class: if !screen_present { "live-stage-tab live-stage-tab--disabled" } else if *stage_tab.read() == StageTab::Screen { "live-stage-tab live-stage-tab--active" } else { "live-stage-tab" },
                            "aria-selected": (screen_present && *stage_tab.read() == StageTab::Screen).to_string(),
                            disabled: !screen_present,
                            onclick: move |_| { stage_tab.set(StageTab::Screen); },
                            "Screen"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            id: "stage-tab-whiteboard",
                            "aria-controls": "stage-panel-whiteboard",
                            class: if *stage_tab.read() == StageTab::Whiteboard { "live-stage-tab live-stage-tab--active" } else { "live-stage-tab" },
                            "aria-selected": (*stage_tab.read() == StageTab::Whiteboard).to_string(),
                            onclick: move |_| { stage_tab.set(StageTab::Whiteboard); },
                            "Whiteboard"
                        }
                        button {
                            r#type: "button",
                            role: "tab",
                            id: "stage-tab-split",
                            "aria-controls": "stage-panel-camera stage-panel-whiteboard",
                            class: if *stage_tab.read() == StageTab::Split { "live-stage-tab live-stage-tab--active" } else { "live-stage-tab" },
                            "aria-selected": (*stage_tab.read() == StageTab::Split).to_string(),
                            onclick: move |_| { stage_tab.set(StageTab::Split); },
                            "Camera + Board"
                        }
                    }
                    // Positioned stage viewport: wraps the active surface (camera/
                    // screen via {video_body}, or the whiteboard) AND anchors the
                    // corner PiP on the Screen tab (the PiP lives inside
                    // {video_body}); ReactionFloats covers the viewport. Wherever
                    // the board shows, the person video docks beside it as its own
                    // panel instead (`--board`, `--split`): as a corner overlay it
                    // covered part of the drawing area.
                    div {
                        class: match (*stage_tab.read(), pip_hidden()) {
                            (StageTab::Split, _) => "live-stage-body live-stage-body--split",
                            (StageTab::Whiteboard, false) => "live-stage-body live-stage-body--board",
                            (StageTab::Whiteboard, true) => "live-stage-body live-stage-body--board live-stage-body--cam-hidden",
                            _ => "live-stage-body",
                        },
                        {video_body}
                        // Whiteboard surface — conditionally MOUNTED so onmounted
                        // measures correct dimensions. The cfg!(not(wasm32)) arm
                        // forces SSR to render it (default tab is Camera under SSR)
                        // so the `live-room-whiteboard` smoke-test substring is
                        // present; in wasm that arm is false, so it still mounts
                        // only when the Whiteboard tab is active -> correct measure.
                        // `key` ties mount identity to everything that changes the
                        // board's width without a resize event (dock collapse, the
                        // docked camera shown/hidden, Whiteboard vs Camera + Board)
                        // so each change forces a remount -> fresh measure.
                        if stage_tab.read().shows_whiteboard() || cfg!(not(target_arch = "wasm32")) {
                            div {
                                class: "live-stage-surface live-stage-surface--whiteboard live-stage-surface--active",
                                role: "tabpanel",
                                id: "stage-panel-whiteboard",
                                "aria-labelledby": "stage-tab-whiteboard",
                                key: "wb-{dock_collapsed()}-{pip_hidden()}-{board_in_split}",
                                crate::live_room_whiteboard::LiveRoomWhiteboard {
                                    state: state.read().whiteboard.clone(),
                                    is_teacher: false,
                                    local_user_id: local_user_id.clone(),
                                    session_id: props.session_id.clone(),
                                    cursors: state.read().cursors.clone(),
                                    draw_open: state.read().draw_open,
                                    on_emit_stroke: EventHandler::new(on_whiteboard_stroke),
                                    on_clear: EventHandler::new(on_whiteboard_clear),
                                    on_cursor: EventHandler::new(on_whiteboard_cursor),
                                }
                            }
                        }
                        crate::live_room_reactions::ReactionFloats {
                            reactions: state.read().reactions.clone(),
                        }
                    }
                }
                // Live poll card — only present while a poll is active. Anyone
                // may vote once; the card flips to a live bar chart after voting
                // or when the teacher ends the poll.
                if let Some(poll) = state.read().polls.active.clone() {
                    crate::live_room_polls::PollVoterCard {
                        poll,
                        on_vote: EventHandler::new(on_poll_vote),
                    }
                }
            }

            div {
                class: if dock_collapsed() { "live-room-sidebars live-dock live-dock--tabbed live-dock--collapsed" } else { "live-room-sidebars live-dock live-dock--tabbed" },
                div {
                    class: "live-dock-bar",
                    role: "tablist",
                    "aria-label": "Session panels",
                    button {
                        r#type: "button",
                        class: "live-dock-collapse",
                        title: if dock_collapsed() { "Expand panel".to_string() } else { "Collapse panel".to_string() },
                        "aria-label": if dock_collapsed() { "Expand panel".to_string() } else { "Collapse panel".to_string() },
                        "aria-expanded": (!dock_collapsed()).to_string(),
                        onclick: move |_| { let n = !dock_collapsed(); dock_collapsed.set(n); },
                        if dock_collapsed() { "\u{203a}" } else { "\u{2039}" }
                    }
                    button {
                        r#type: "button", role: "tab",
                        id: "dock-tab-chat",
                        "aria-controls": "dock-panel-chat",
                        class: if *dock_tab.read() == DockTab::Chat { "live-dock-tab live-dock-tab--active" } else { "live-dock-tab" },
                        "aria-selected": (*dock_tab.read() == DockTab::Chat).to_string(),
                        onclick: move |_| { let mut t = dock_tab; t.set(DockTab::Chat); let mut s = chat_seen; s.set(state.read().messages.len()); dock_collapsed.set(false); },
                        "Chat"
                        {
                            let unread = if *dock_tab.read() == DockTab::Chat { 0 } else { state.read().messages.len().saturating_sub(chat_seen()) };
                            if unread > 0 { rsx! { span { class: "live-dock-tab__unread", "{unread}" } } } else { rsx! {} }
                        }
                    }
                    button {
                        r#type: "button", role: "tab",
                        id: "dock-tab-people",
                        "aria-controls": "dock-panel-people",
                        class: if *dock_tab.read() == DockTab::People { "live-dock-tab live-dock-tab--active" } else { "live-dock-tab" },
                        "aria-selected": (*dock_tab.read() == DockTab::People).to_string(),
                        onclick: move |_| { let mut t = dock_tab; t.set(DockTab::People); dock_collapsed.set(false); },
                        "People"
                    }
                    button {
                        r#type: "button", role: "tab",
                        id: "dock-tab-hands",
                        "aria-controls": "dock-panel-hands",
                        class: if *dock_tab.read() == DockTab::Hands { "live-dock-tab live-dock-tab--active" } else { "live-dock-tab" },
                        "aria-selected": (*dock_tab.read() == DockTab::Hands).to_string(),
                        onclick: move |_| { let mut t = dock_tab; t.set(DockTab::Hands); dock_collapsed.set(false); },
                        "Hands"
                    }
                }
                {match state.read().command_error.as_ref() {
                    Some(reason) => rsx! { div { class: "system-state system-state--error", "Command failed: {reason}" } },
                    None => rsx! {},
                }}
                // Reactions live in the side rail with chat/people/hands, the way
                // every other live-class product groups them: the stage column is
                // for the lesson, this column is for the room talking back. It
                // sits above the panels so it stays reachable whichever tab is
                // open, and is hidden with them when the dock is collapsed.
                crate::live_room_reactions::ReactionBar {
                    on_react: EventHandler::new(on_react),
                }
                div { class: "live-dock-panels",
                    div {
                        class: if *dock_tab.read() == DockTab::Chat { "live-dock-panel live-dock-panel--active" } else { "live-dock-panel" },
                        role: "tabpanel",
                        id: "dock-panel-chat",
                        "aria-labelledby": "dock-tab-chat",
                        LiveRoomChat {
                            messages: state.read().messages.clone(),
                            is_teacher: false,
                            on_send: EventHandler::new(on_send),
                            on_delete: EventHandler::new(on_delete),
                        }
                    }
                    div {
                        class: if *dock_tab.read() == DockTab::People { "live-dock-panel live-dock-panel--active" } else { "live-dock-panel" },
                        role: "tabpanel",
                        id: "dock-panel-people",
                        "aria-labelledby": "dock-tab-people",
                        LiveRoomPresence {
                            count: state.read().presence_count,
                            participants: state.read().participants.clone(),
                            is_teacher: false,
                        }
                    }
                    div {
                        class: if *dock_tab.read() == DockTab::Hands { "live-dock-panel live-dock-panel--active" } else { "live-dock-panel" },
                        role: "tabpanel",
                        id: "dock-panel-hands",
                        "aria-labelledby": "dock-tab-hands",
                        LiveRoomHandRaise {
                            is_teacher: false,
                            my_hand_raised: state.read().my_hand_raised,
                            queue: state.read().queue.clone(),
                            on_raise: EventHandler::new(on_raise),
                            on_accept: EventHandler::new(on_accept),
                            on_demote: EventHandler::new(on_demote),
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// LiveRoomSidebars — extracted so tests can render the sidebar block with
// pre-seeded state. The handlers default to no-ops, which is sufficient for
// SSR smoke tests that only assert on rendered HTML.
// ---------------------------------------------------------------------------

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomSidebarsProps {
    pub state: Signal<LiveRoomState>,
    #[props(default)]
    pub on_send: EventHandler<String>,
    #[props(default)]
    pub on_delete: EventHandler<String>,
    #[props(default)]
    pub on_raise: EventHandler<bool>,
    #[props(default)]
    pub on_accept: EventHandler<String>,
    #[props(default)]
    pub on_demote: EventHandler<String>,
}

#[allow(non_snake_case)]
pub fn LiveRoomSidebars(props: LiveRoomSidebarsProps) -> Element {
    let snapshot = props.state.read().clone();

    // `CommandFailed` toast — rendered above the right-rail sidebars so the
    // operator notices it before scanning the queue.
    let command_toast: Element = match snapshot.command_error.as_ref() {
        Some(reason) => rsx! {
            div { class: "system-state system-state--error",
                "Command failed: {reason}"
            }
        },
        None => rsx! {},
    };

    rsx! {
        div { class: "live-room-sidebars",
            {command_toast}
            LiveRoomChat {
                messages: snapshot.messages.clone(),
                is_teacher: snapshot.is_teacher,
                on_send: props.on_send,
                on_delete: props.on_delete,
            }
            LiveRoomPresence {
                count: snapshot.presence_count,
                participants: snapshot.participants.clone(),
                is_teacher: snapshot.is_teacher,
            }
            LiveRoomHandRaise {
                is_teacher: snapshot.is_teacher,
                my_hand_raised: snapshot.my_hand_raised,
                queue: snapshot.queue.clone(),
                on_raise: props.on_raise,
                on_accept: props.on_accept,
                on_demote: props.on_demote,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// End-of-class countdown + warning
// ---------------------------------------------------------------------------
// Both components are public and role-agnostic so the teacher broadcast view
// mounts the SAME markup with `is_staff: true` — the student and staff rooms
// must not drift apart on when a class is about to end.

/// Threshold at which the header countdown turns from neutral to a warning
/// tone, matching the tenant default `live_end_warning_minutes = 5`. Purely
/// cosmetic: the authoritative warning is the server's `SessionEndingSoon`.
const COUNTDOWN_WARNING_SECONDS: i64 = 5 * 60;

/// One countdown tick. Mirrors [`transient_banner_delay`]: a real timer in the
/// browser, the WebView bridge delay natively. Host (test) builds never drive
/// this future to completion, so the loop below simply never ticks there.
async fn countdown_tick_delay() {
    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::TimeoutFuture::new(1_000).await;
    #[cfg(not(target_arch = "wasm32"))]
    crate::live_room_native::delay(1_000).await;
}

#[derive(Props, Clone, PartialEq)]
pub struct SessionCountdownProps {
    /// RFC3339 instant at which the server auto-ends the class. `None` — or an
    /// unparseable value — renders **nothing**: no countdown, no placeholder,
    /// which is what a session with `auto_end_at IS NULL` must look like.
    pub auto_end_at: Option<String>,
}

/// "Ends in 04:37" for the live-room header.
///
/// The per-second tick lives in this component and nowhere else: the parent
/// never reads the tick signal, so a ticking countdown re-renders this badge
/// only, not the whole room (which would re-clone the entire `LiveRoomState`,
/// the chat buffer included, once a second).
#[allow(non_snake_case)]
pub fn SessionCountdown(props: SessionCountdownProps) -> Element {
    // Hooks first and unconditionally. The deadline can appear, move (the
    // teacher extended) or vanish between renders, so none of them may be
    // gated on it.
    let mut tick = use_signal(|| 0u64);

    // The tick task is owned by this scope and cancelled with it, but an
    // explicit liveness flag makes the teardown independent of that: once the
    // component is dropped the loop stops writing and exits at its next wake.
    let alive = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(true)));
    {
        let alive = alive.clone();
        use_drop(move || alive.set(false));
    }
    use_future(move || {
        let alive = alive.clone();
        async move {
            loop {
                countdown_tick_delay().await;
                if !alive.get() {
                    break;
                }
                let next = tick.peek().wrapping_add(1);
                tick.set(next);
            }
        }
    });

    // Subscribing to the tick HERE is what re-renders the badge every second.
    // The value itself is meaningless; the remaining time is recomputed from
    // the wall clock below so the display cannot drift with a slow timer.
    let _tick = tick();

    let Some(deadline) = props
        .auto_end_at
        .as_deref()
        .and_then(crate::live_room_session::parse_deadline)
    else {
        return rsx! {};
    };
    let remaining = crate::live_room_session::seconds_until(deadline, chrono::Utc::now());
    let label = format!(
        "Ends in {}",
        crate::live_room_session::format_countdown(remaining)
    );
    let tone = if remaining <= COUNTDOWN_WARNING_SECONDS {
        BadgeTone::Warning
    } else {
        BadgeTone::Neutral
    };

    rsx! {
        span {
            class: "live-room-ends-in",
            title: "This class ends automatically at the scheduled time unless a teacher extends it",
            Badge { label, tone }
        }
    }
}

/// Warning copy shared by the student and staff renderings of the banner.
/// Pure so the wording — including the "less than a minute" tail, where a
/// rounded "0 minutes" would read as a bug — is unit-testable.
pub fn end_warning_message(seconds_remaining: i64) -> String {
    let seconds = seconds_remaining.max(0);
    if seconds < 60 {
        "This class ends in less than a minute.".to_string()
    } else {
        let minutes = seconds / 60;
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        format!("This class ends in about {minutes} {unit}.")
    }
}

/// Map an extend failure onto copy the teacher can act on. The server answers
/// 422 when the per-session extension ceiling is used up: that is a limit, not
/// a fault, and must not read like a crash.
pub fn extend_error_message(error: &crate::api::ApiError) -> String {
    match error {
        crate::api::ApiError::Status(422, _) => format!(
            "This class has already been extended by the maximum {} minutes.",
            crate::live_room_session::MAX_EXTENSION_MINUTES
        ),
        crate::api::ApiError::Status(403, _) => {
            "You don't have permission to extend this class.".to_string()
        }
        crate::api::ApiError::Status(404, _) => {
            "This class is no longer live, so it can't be extended.".to_string()
        }
        other => format!("Couldn't extend the class ({other})."),
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct SessionEndWarningProps {
    pub session_id: String,
    /// Seconds left at the moment the server sent `SessionEndingSoon`.
    pub seconds_remaining: i64,
    /// Minutes already added to this session. Gates the Extend control at the
    /// per-session ceiling so staff get a disabled button and an explanation
    /// instead of a 422.
    #[props(default)]
    pub extended_minutes: i32,
    /// Course staff get **Extend 15 min** and **End now**. For everyone else
    /// the banner is informational: a student must never be shown a control
    /// they cannot use.
    #[props(default)]
    pub is_staff: bool,
    /// Fired after a successful extend with the fresh
    /// `(auto_end_at, extended_minutes)`, so the host can recover immediately
    /// instead of waiting for the room-wide `SessionEndsAt` broadcast.
    #[props(default)]
    pub on_extended: EventHandler<(Option<String>, i32)>,
    /// Fired when staff press "End now". The teacher view wires this to its
    /// existing end-class flow; it is never rendered for students.
    #[props(default)]
    pub on_end_now: EventHandler<()>,
}

/// The end-of-class warning banner.
#[allow(non_snake_case)]
pub fn SessionEndWarning(props: SessionEndWarningProps) -> Element {
    // Hooks first and unconditionally — `is_staff` must not gate one, or a
    // role flip mid-session would shift the hook indices under the scope.
    let api = use_context::<Signal<crate::api::ApiContext>>();
    let mut pending = use_signal(|| false);
    let mut extend_error: Signal<Option<String>> = use_signal(|| None);

    let step = crate::live_room_session::EXTEND_STEP_MINUTES;
    let max_extension = crate::live_room_session::MAX_EXTENSION_MINUTES;
    let room_to_extend = crate::live_room_session::can_extend(props.extended_minutes, step);
    let message = end_warning_message(props.seconds_remaining);
    let on_end_now = props.on_end_now;

    let on_extend = {
        let session_id = props.session_id.clone();
        let on_extended = props.on_extended;
        move |_: dioxus::events::MouseEvent| {
            // Double-press guard: one in-flight extend at a time, so a jumpy
            // click does not add 30 minutes.
            if *pending.peek() {
                return;
            }
            let session_id = session_id.clone();
            let ctx = api.read().clone();
            pending.set(true);
            extend_error.set(None);
            spawn(async move {
                let result = crate::api::extend_session(&ctx, &session_id, step).await;
                pending.set(false);
                match result {
                    Ok(dto) => {
                        // The server also broadcasts `SessionEndsAt` to the
                        // whole room; this callback just means the teacher who
                        // pressed the button does not wait on the socket.
                        on_extended.call((dto.auto_end_at, dto.extended_minutes));
                    }
                    Err(e) => extend_error.set(Some(extend_error_message(&e))),
                }
            });
        }
    };

    rsx! {
        div {
            class: "live-room-banner live-room-banner--warn live-room-end-warning",
            role: "status",
            "aria-live": "polite",
            span { class: "live-room-end-warning__message", "{message}" }
            if props.is_staff {
                div { class: "live-room-end-warning__actions",
                    Button {
                        label: format!("Extend {step} min"),
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Sm,
                        disabled: !room_to_extend,
                        loading: pending(),
                        on_click: on_extend,
                    }
                    Button {
                        label: "End now".to_string(),
                        variant: ButtonVariant::Destructive,
                        size: ButtonSize::Sm,
                        on_click: move |_| on_end_now.call(()),
                    }
                }
                // Spelled out rather than hidden in a tooltip: staff need to
                // know WHY the control is dead before they go looking for it.
                if !room_to_extend {
                    p { class: "live-room-end-warning__limit",
                        "This class has already been extended by the maximum {max_extension} minutes."
                    }
                }
            }
            if let Some(reason) = extend_error() {
                p { class: "form-error", "{reason}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Persistent socket — browser and native WebView renderers
// ---------------------------------------------------------------------------

fn use_persistent_socket(
    session_id: String,
    viewer_jwt: String,
    local_user_id: String,
    state: Signal<LiveRoomState>,
    publisher: Signal<Option<crate::live_room_whip::WhipPublisher>>,
    banner: Signal<Option<String>>,
    ice_servers: Vec<crate::live_room_whep::IceServerConfig>,
) -> std::rc::Rc<std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> {
    use std::cell::RefCell;
    use std::rc::Rc;

    // Allocate the Rc once per component mount via `use_hook` so the SAME
    // Rc is returned on every render. Without this, the function would
    // re-allocate a fresh empty Rc each render — the live socket would
    // sit inside the first-render Rc captured by `use_effect`, while the
    // on_send / on_raise closures created on each subsequent render would
    // close over a brand-new empty Rc and silently drop user actions.
    let socket: Rc<RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>> =
        use_hook(|| Rc::new(RefCell::new(None)));

    // Optional session — present when this view is rendered inside the
    // route-owned `LiveSessionShell` wrapper. When present, the
    // `StudentPublishing` handler asks the session to attach a WHEP viewer
    // to the promoted student's feed.
    let session: Option<Signal<crate::live_room_session::LiveRoomSession>> =
        try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

    // Read the current access token from the ApiContext signal so the WS URL
    // carries `?access_token=<jwt>`. The backend auth middleware
    // (`require_auth`) requires this query param for WebSocket upgrades —
    // browsers cannot attach an `Authorization` header to a WS handshake,
    // so without the query param the upgrade returns 401 and chat /
    // presence / hand-raise events never reach the client.
    let api_ctx_signal = use_context::<Signal<crate::api::ApiContext>>();

    // Lifetime guard for the reconnect loop: set on unmount so any pending
    // backoff/reconnect task stops instead of resurrecting a socket.
    let closed: Rc<std::cell::Cell<bool>> = use_hook(|| Rc::new(std::cell::Cell::new(false)));
    {
        let closed_d = closed.clone();
        let socket_d = socket.clone();
        use_drop(move || {
            closed_d.set(true);
            if let Some(mut s) = socket_d.borrow_mut().take() {
                s.close();
            }
        });
    }

    let socket_for_effect = socket.clone();
    let closed_for_effect = closed.clone();
    use_effect(move || {
        // Guard: launch the reconnecting socket only once per mount.
        if socket_for_effect.borrow().is_some() {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        let origin = {
            let configured_api_origin = api_ctx_signal.read().base_url.clone();
            if configured_api_origin.is_empty() {
                web_sys::window()
                    .and_then(|window| window.location().origin().ok())
                    .unwrap_or_default()
            } else {
                configured_api_origin
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let origin = api_ctx_signal.read().base_url.clone();

        // URL builder — re-reads the freshest ApiContext token each connect,
        // or uses the override handed back by a 4001 token refresh.
        let session_id_url = session_id.clone();
        let api_ctx_for_url = api_ctx_signal;
        let make_url: Rc<dyn Fn(Option<String>) -> String> = Rc::new(move |override_token| {
            let token = override_token.unwrap_or_else(|| api_ctx_for_url.read().id_token.clone());
            crate::live_room_session::build_ws_url(
                &origin,
                &session_id_url,
                &token,
                crate::api::selected_workspace_id().as_deref(),
            )
        });

        // Per-message handler (unchanged hydration of component state).
        // Signals are `Copy`; copy into a local `mut` inside the `Fn` closure
        // so we don't mutably borrow a captured variable.
        let state_cb = state;
        let publisher_cb = publisher;
        let banner_cb = banner;
        let session_cb = session;
        let viewer_jwt_cb = viewer_jwt.clone();
        let local_user_id_cb = local_user_id.clone();
        let ice_servers_cb = ice_servers.clone();
        let socket_evt = socket_for_effect.clone();
        let closed_cb = closed_for_effect.clone();
        let on_event: Rc<dyn Fn(crate::live_room_socket::ServerEvent)> = Rc::new(move |evt| {
            let is_session_end = matches!(evt, crate::live_room_socket::ServerEvent::SessionEnded);
            {
                let mut state_w = state_cb;
                let mut current = state_w.write();
                apply_event_to_state(
                    &mut current,
                    evt,
                    &socket_evt,
                    publisher_cb,
                    banner_cb,
                    session_cb,
                    viewer_jwt_cb.clone(),
                    &local_user_id_cb,
                    &ice_servers_cb,
                );
            }
            // The class ended on purpose — stop the reconnect loop so the
            // server's close isn't retried (and surfaced) as a failure.
            if is_session_end {
                closed_cb.set(true);
                if let Some(mut s) = socket_evt.borrow_mut().take() {
                    s.close();
                }
            }
        });

        let refresh: Rc<
            dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>>>>,
        > = Rc::new(
            || -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>>>> {
                Box::pin(crate::api::refresh_access_token())
            },
        );

        // Surface connection status through the banner so a dropped socket is
        // visible instead of silent.
        let status_banner = banner;
        let on_status: Rc<dyn Fn(crate::live_room_socket::ConnStatus)> = Rc::new(move |st| {
            use crate::live_room_socket::ConnStatus;
            let mut b = status_banner;
            match st {
                ConnStatus::Connected | ConnStatus::Connecting => b.set(None),
                ConnStatus::Reconnecting => b.set(Some("Reconnecting to the live room…".into())),
                ConnStatus::Disconnected => b.set(Some(
                    "Disconnected from the live room — reload to rejoin.".into(),
                )),
            }
        });

        crate::live_room_socket::conn::connect_reconnecting(
            socket_for_effect.clone(),
            closed_for_effect.clone(),
            make_url,
            on_event,
            refresh,
            on_status,
        );
    });

    socket
}

// ---------------------------------------------------------------------------
// Event → state mutation
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn apply_event_to_state(
    state: &mut LiveRoomState,
    evt: crate::live_room_socket::ServerEvent,
    _socket: &std::rc::Rc<
        std::cell::RefCell<Option<crate::live_room_socket::conn::LiveRoomSocket>>,
    >,
    mut publisher: Signal<Option<crate::live_room_whip::WhipPublisher>>,
    mut banner: Signal<Option<String>>,
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
    viewer_jwt: String,
    local_user_id: &str,
    ice_servers: &[crate::live_room_whep::IceServerConfig],
) {
    use crate::live_room_socket::ServerEvent;
    match evt {
        ServerEvent::Chat {
            id,
            sender_display_name,
            body,
            created_at,
            ..
        } => {
            state.messages.push(ChatMessage {
                id,
                sender_display_name,
                body,
                created_at,
                deleted: false,
            });
            trim_chat_messages(&mut state.messages);
        }
        ServerEvent::ChatDeleted { id } => {
            for m in state.messages.iter_mut() {
                if m.id == id {
                    m.deleted = true;
                    m.body = "[deleted]".into();
                }
            }
        }
        ServerEvent::PresenceCount { count } => {
            state.presence_count = count;
        }
        ServerEvent::PresenceList { participants } => {
            state.participants = Some(
                participants
                    .into_iter()
                    .map(|p| PresenceParticipant {
                        user_id: p.user_id,
                        display_name: p.display_name,
                        role: p.role,
                    })
                    .collect(),
            );
        }
        ServerEvent::HandRaiseChanged {
            user_id,
            raised,
            display_name,
            queue_position,
        } => {
            // Reconcile the local button with the server's view of THIS user's
            // hand, so a teacher-side dismiss (or a promote that lowers it)
            // flips the control back. Empty id = SSR/tests: skip.
            if !local_user_id.is_empty() && user_id == local_user_id {
                state.my_hand_raised = raised;
            }
            if raised && queue_position.is_some() {
                if !state.queue.iter().any(|e| e.user_id == user_id) {
                    // Prefer the server-supplied display_name; fall back to a
                    // short id only when the server omits it (older builds).
                    let label = if display_name.is_empty() {
                        let short: String = user_id.chars().take(8).collect();
                        format!("user-{short}")
                    } else {
                        display_name.clone()
                    };
                    state.queue.push(HandRaiseEntry {
                        user_id: user_id.clone(),
                        display_name: label,
                    });
                }
            } else {
                state.queue.retain(|e| e.user_id != user_id);
            }
        }
        ServerEvent::Promoted {
            publish_url,
            publish_password,
            ..
        } => {
            // Kick off audio publish for the promoted student and store the
            // returned WhipPublisher so Demoted can close() it.
            let mut publisher = publisher;
            let mut banner = banner;
            let promoted_ice = ice_servers.to_vec();
            spawn(async move {
                match crate::live_room_audio_publisher::publish_audio(
                    &publish_url,
                    &publish_password,
                    &promoted_ice,
                )
                .await
                {
                    Ok(p) => publisher.set(Some(p)),
                    Err(e) => {
                        // The student was just called on to speak. Logging this
                        // to the console meant a mic held by another app, or a
                        // denied permission, looked to them like the teacher
                        // simply never unmuted them — they sat silent with no
                        // idea anything had failed. `publish_audio` already
                        // returns a humanized sentence, so show it.
                        tracing::warn!(error = %e, "promoted-student audio publish failed");
                        banner.set(Some(e));
                    }
                }
            });
        }
        ServerEvent::Demoted { user_id, .. } => {
            // Take the publisher out and close it. close(self) is async, so
            // we move it into a spawn_local task: it stops the local mic
            // capture and tears down the WHIP PeerConnection (DELETE
            // resource_url).
            if let Some(mut p) = publisher.write().take() {
                spawn(async move {
                    let _ = p.close().await;
                });
            }
            // Every other participant watching the demoted student closes the
            // WHEP viewer they opened on `StudentPublishing`, so the audio/tile
            // stops cleanly instead of lingering as a dead peer connection.
            if let Ok(parsed) = uuid::Uuid::parse_str(&user_id) {
                #[cfg(target_arch = "wasm32")]
                if let Some(mut session_sig) = session {
                    // Take the viewer out synchronously and close the OWNED
                    // value in a detached task — no signal guard held across
                    // the teardown awaits.
                    if let Some(mut viewer) = session_sig.write().take_student_viewer(parsed) {
                        spawn(async move {
                            let _ = viewer.close().await;
                        });
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                spawn(async move {
                    let key = format!("student-{parsed}");
                    let element = format!("live-room-student-audio-{parsed}");
                    let _ = crate::live_room_native::stop_viewer(&key, Some(&element)).await;
                });
            }
        }
        ServerEvent::Kicked { .. } => {
            // Server closes the socket; nothing more to do client-side.
        }
        ServerEvent::SessionEnded => {
            // Swap the stage to the ended panel and stop the reconnect loop —
            // without the flag the socket driver would treat the server's
            // close as a drop and show "Disconnected — reload to rejoin",
            // which reads as a failure rather than the class simply ending.
            // Terminal state: the countdown and the "ending soon" warning have
            // nothing left to say once the class is actually over.
            state.session_ended = true;
            state.end_warning_seconds = None;
            banner.set(None);
        }
        ServerEvent::SessionEndsAt {
            auto_end_at,
            extended_minutes,
        } => {
            // The deadline moved — almost always because a teacher extended.
            // Clearing the warning is the visible half of that: the room must
            // recover, not keep shouting about an end that is no longer
            // imminent. The server re-warns (it cleared `end_warning_sent_at`)
            // when the new deadline approaches.
            state.auto_end_at = auto_end_at;
            state.extended_minutes = extended_minutes;
            state.end_warning_seconds = None;
        }
        ServerEvent::SessionEndingSoon {
            auto_end_at,
            seconds_remaining,
        } => {
            // Trust the deadline that came with the warning: it is the value
            // the server measured `seconds_remaining` against, so the banner
            // and the header countdown cannot disagree.
            state.auto_end_at = Some(auto_end_at);
            state.end_warning_seconds = Some(seconds_remaining.max(0));
        }
        ServerEvent::StudentPublishing {
            user_id,
            path,
            whep_url,
            ..
        } => {
            // Ask the session aggregate (if provided by the route shell) to
            // open a WHEP subscription onto the promoted student's feed so
            // their tile appears in the strip without us having to manage a
            // viewer locally.
            if let Some(session_sig) = session {
                let uid = user_id.clone();
                let viewer_jwt = viewer_jwt.clone();
                // Prefer the server-supplied full WHEP URL (built from the
                // public WebRTC base). Fall back to deriving it from `path`
                // against the session origin for older servers that omit it.
                let url = if whep_url.is_empty() {
                    crate::live_room_session::whep_url_for_path(
                        &session_sig.read().config().api_origin,
                        &path,
                    )
                } else {
                    whep_url.clone()
                };
                #[cfg(target_arch = "wasm32")]
                spawn(async move {
                    // Signal is Copy; a local mutable re-bind keeps the outer
                    // binding target-agnostic.
                    let mut session_sig = session_sig;
                    if let Ok(parsed) = uuid::Uuid::parse_str(&uid) {
                        // Negotiate with NO session-signal guard held
                        // (subscribe_student retries the transient
                        // inactive window), then swap in with a short
                        // synchronous section.
                        match crate::live_room_session::subscribe_student(&url, &viewer_jwt).await {
                            Ok(viewer) => {
                                let prev = session_sig.write().set_student_viewer(parsed, viewer);
                                if let Some(mut prev) = prev {
                                    wasm_bindgen_futures::spawn_local(async move {
                                        let _ = prev.close().await;
                                    });
                                }
                            }
                            Err(e) => {
                                web_sys::console::warn_1(
                                    &format!("student WHEP attach failed: {e}").into(),
                                );
                            }
                        }
                    }
                });
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let student_ice = crate::live_room_native::map_ice_servers(ice_servers);
                    spawn(async move {
                        if let Ok(parsed) = uuid::Uuid::parse_str(&uid) {
                            let key = format!("student-{parsed}");
                            let element = format!("live-room-student-audio-{parsed}");
                            if let Err(error) = crate::live_room_native::view(
                                crate::live_room_native::ViewRequest {
                                    element_id: element,
                                    key,
                                    url,
                                    password: viewer_jwt,
                                    ice_servers: student_ice,
                                },
                            )
                            .await
                            {
                                tracing::debug!(%error, "native student WHEP attach failed");
                            }
                        }
                    });
                }
            }
        }
        ServerEvent::RateLimited { retry_after_ms } => {
            banner.set(Some(format!(
                "Rate limited — try again in {} ms",
                retry_after_ms
            )));
            let mut banner = banner;
            spawn(async move {
                transient_banner_delay().await;
                banner.set(None);
            });
        }
        ServerEvent::Error { code, message } => {
            banner.set(Some(format!("[{code}] {message}")));
            let mut banner = banner;
            spawn(async move {
                transient_banner_delay().await;
                banner.set(None);
            });
        }
        ServerEvent::WhiteboardStroke { stroke } => {
            let mapped = map_socket_stroke(stroke);
            if let Err(e) =
                crate::live_room_whiteboard::append_stroke(&mut state.whiteboard, mapped)
            {
                state.command_error = Some(format!("whiteboard_stroke: {e}"));
            }
        }
        ServerEvent::WhiteboardSnapshot { strokes } => {
            // Socket hydration: replace the board so late joiners and
            // reconnects see what was drawn before they arrived.
            let mapped = strokes.into_iter().map(map_socket_stroke).collect();
            crate::live_room_whiteboard::apply_snapshot(&mut state.whiteboard, mapped);
        }
        ServerEvent::WhiteboardStrokeRemoved { stroke_id } => {
            crate::live_room_whiteboard::remove_stroke(&mut state.whiteboard, &stroke_id);
        }
        ServerEvent::WhiteboardClear => {
            crate::live_room_whiteboard::clear_board(&mut state.whiteboard);
        }
        ServerEvent::Reaction { emoji, .. } => {
            crate::live_room_reactions::push_reaction(
                &mut state.reactions,
                &mut state.reaction_seq,
                emoji,
            );
        }
        ServerEvent::WhiteboardCursor {
            user_id,
            display_name,
            x,
            y,
        } => {
            crate::live_room_whiteboard::apply_cursor_event(
                &mut state.cursors,
                user_id,
                display_name,
                x,
                y,
            );
        }
        ServerEvent::DrawPermissionChanged { open } => {
            state.draw_open = open;
        }
        ServerEvent::PollStarted {
            poll_id,
            question,
            options,
        } => {
            state.polls.on_started(poll_id, question, options);
        }
        ServerEvent::PollResults { poll_id, counts } => {
            state.polls.on_results(&poll_id, counts);
        }
        ServerEvent::PollEnded { poll_id, counts } => {
            state.polls.on_ended(&poll_id, counts);
        }
        ServerEvent::BreakoutOpened { rooms } => {
            state.breakout.on_opened(map_socket_breakout_rooms(rooms));
        }
        ServerEvent::BreakoutUpdated { rooms } => {
            state.breakout.on_updated(map_socket_breakout_rooms(rooms));
        }
        ServerEvent::BreakoutClosed => {
            state.breakout.on_closed();
            // Everyone returns to the main room — re-attach the main WHEP feed
            // so the student's video flips back from the breakout sub-room.
            reattach_main_whep(session, &state.main_url, &viewer_jwt, ice_servers);
        }
        ServerEvent::BreakoutSnapshot { open, rooms } => {
            state
                .breakout
                .on_snapshot(open, map_socket_breakout_rooms(rooms));
        }
        ServerEvent::BreakoutAssignment {
            room_id,
            room_name,
            whep_url,
            ..
        } => {
            // The targeted assignment is already filtered to this recipient
            // server-side. Update local state and re-subscribe the main WHEP
            // viewer to the assigned room (or back to the main feed).
            let resub = state
                .breakout
                .on_my_assignment(room_id, room_name, whep_url);
            match resub {
                // Assigned to a breakout room → subscribe to its feed.
                Some(url) if !url.is_empty() => {
                    reattach_main_whep(session, &url, &viewer_jwt, ice_servers);
                }
                // Back to the main room (or an empty url) → main feed.
                _ => {
                    reattach_main_whep(session, &state.main_url, &viewer_jwt, ice_servers);
                }
            }
        }
        ServerEvent::CommandFailed { command, reason } => {
            // Surface server-side command failures as a `.system-state--error`
            // toast in the right rail. The reason is already user-facing per
            // the server contract; the command name lands in the same line
            // so operators can correlate. Operators dismiss the toast by
            // re-issuing the command or by the next CommandFailed event
            // overwriting the slot.
            state.command_error = Some(format!("{command}: {reason}"));
        }
    }
}

async fn transient_banner_delay() {
    #[cfg(target_arch = "wasm32")]
    gloo_timers::future::TimeoutFuture::new(5_000).await;
    #[cfg(not(target_arch = "wasm32"))]
    crate::live_room_native::delay(5_000).await;
}

/// How often a student's view checks whether its WebRTC viewer has connected.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const WEBRTC_WATCH_POLL_MS: u32 = 250;

/// How long a viewer keeps waiting for WebRTC while not one of its ICE
/// connectivity checks has been answered, before it switches to HLS.
///
/// A reachable MediaMTX answers the first check within a round trip of the
/// answer being applied (measured: under 0.5s on the LAN), so silence for this
/// long means no candidate pair works from this network. That is every student
/// outside the media server's network on a deployment without TURN: the node is
/// behind carrier-grade NAT, it can only advertise private and loopback
/// addresses, and the browser would sit in `checking` for ~30s before declaring
/// `failed`. Students used to stare at a black stage for a fixed 12s window
/// before HLS even started.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const WEBRTC_NO_PATH_GRACE_MS: u32 = 2_000;

/// The same grace when a TURN relay is configured: the browser first has to
/// allocate a relay on a third-party server, which costs extra round trips
/// before its first connectivity check can be answered.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const WEBRTC_NO_PATH_GRACE_TURN_MS: u32 = 5_000;

/// Ceiling for a viewer that HAS a working ICE path (a check was answered) but
/// has not finished DTLS. It is on its way to the low-latency path, so it keeps
/// the old, generous window rather than being pushed onto HLS.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
const WEBRTC_ESTABLISH_LIMIT_MS: u32 = 12_000;

/// What the WebRTC connection watch does after one poll.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebrtcWatch {
    /// Media flows over WebRTC; stop watching.
    Connected,
    /// Not decided yet; poll again.
    Wait,
    /// Switch this viewer to HLS now.
    FallBack,
}

/// Decide, from the peer connection's own state, whether a viewer's WebRTC
/// attempt has succeeded, failed, or deserves more time.
///
/// `connection_state` / `ice_connection_state` are the browser's
/// `RTCPeerConnection.connectionState` / `.iceConnectionState` strings, and
/// `waited_ms` counts from the moment the WHEP answer was applied. Pure, so the
/// timing policy is unit-testable on the host.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn webrtc_watch_step(
    connection_state: &str,
    ice_connection_state: &str,
    waited_ms: u32,
    relay_configured: bool,
) -> WebrtcWatch {
    match connection_state {
        "connected" => return WebrtcWatch::Connected,
        "failed" | "closed" => return WebrtcWatch::FallBack,
        _ => {}
    }
    // ICE reports `connected` as soon as one candidate pair's check has been
    // answered: the server is reachable and only the DTLS handshake remains.
    let path_found = matches!(ice_connection_state, "connected" | "completed");
    let limit = if path_found {
        WEBRTC_ESTABLISH_LIMIT_MS
    } else if relay_configured {
        WEBRTC_NO_PATH_GRACE_TURN_MS
    } else {
        WEBRTC_NO_PATH_GRACE_MS
    };
    if waited_ms >= limit {
        WebrtcWatch::FallBack
    } else {
        WebrtcWatch::Wait
    }
}

/// Drop the HLS players warmed up for this viewer's surfaces (no-op if none).
#[cfg(target_arch = "wasm32")]
fn cancel_hls_prewarms() {
    let _ = cancel_hls_prewarm("live-room-main-video");
    let _ = cancel_hls_prewarm("live-room-screen-video");
}

/// Switch this viewer to HLS after the WebRTC peer connection has failed.
///
/// WebRTC stays the primary path: this runs only once ICE has actually failed
/// or has not connected within the establishment window. Where the media
/// server's ICE port is unreachable — a student on another ISP, a node behind
/// carrier NAT, a network that blocks UDP — HLS reaches them over the same
/// HTTPS edge that already serves the app, at higher latency but with video.
///
/// When the server offered no fallback URL (`hls_fallback_enabled` off, or an
/// HLS session that never needed one) the failure is surfaced instead, so the
/// student still gets an explanation rather than an endless spinner.
///
/// `on_hls` is raised before either surface is touched: from then on hls.js
/// owns the screen surface too, and the screen loop in `render_webrtc` must
/// not bind a WebRTC stream over it.
#[cfg(target_arch = "wasm32")]
async fn fall_back_to_hls(
    hls_main: &Option<String>,
    hls_screen: &Option<String>,
    on_hls: &std::rc::Rc<std::cell::Cell<bool>>,
    err: &mut Signal<Option<String>>,
) {
    let Some(main) = hls_main.as_ref().filter(|u| !u.is_empty()) else {
        err.set(Some(
            "Couldn't reach the video stream on this network. The class is still \
             running — try again, or rejoin from a different network."
                .to_string(),
        ));
        return;
    };
    on_hls.set(true);
    web_sys::console::info_1(&"live: WebRTC unreachable, switching this viewer to HLS".into());
    // Drop the dead WHEP stream from BOTH surfaces before handing them to
    // hls.js. A `<video>` whose `srcObject` is set ignores `src` entirely, so
    // an element still bound to the failed MediaStream silently plays nothing
    // no matter how correct the HLS URL is — which is exactly what happened to
    // the screen surface when only the camera was being cleared here.
    fn detach_stream(id: &str) {
        if let Some(el) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id(id))
        {
            use wasm_bindgen::JsCast;
            if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                media_el.set_src_object(None);
            }
        }
    }
    detach_stream("live-room-main-video");
    detach_stream("live-room-screen-video");
    match attach_hls("live-room-main-video", main).await {
        Ok(_) => {
            err.set(None);
            if let Some(screen) = hls_screen.as_ref().filter(|u| !u.is_empty()) {
                let _ = attach_hls("live-room-screen-video", screen).await;
            }
        }
        Err(e) => {
            err.set(Some(format!(
                "Couldn't reach the video stream on this network, and the backup \
                 stream failed too ({e:?}). Try again, or rejoin from a different network."
            )));
        }
    }
}

/// Attach a remote WHEP stream to a `<video>` element **and actually start it**.
///
/// The `autoplay` attribute is not enough on its own. A WHEP stream carries
/// audio, and browsers refuse to auto-start audible media without a user
/// gesture — the element then sits at `readyState 0`, paused, showing black,
/// while the server is happily delivering H264 + Opus. Every WebRTC student saw
/// exactly that: MediaMTX logged `is reading from path ... 2 tracks`, and the
/// player never moved.
///
/// The HLS path solved this in `feature-loader.js` (`startPlayback`), but that
/// file only covers hls.js playback, so the WHEP attach sites — which set
/// `srcObject` directly from Rust — were never covered.
///
/// Try unmuted first, because a student should hear the class. If the policy
/// refuses, retry muted, which is always permitted; the element renders
/// `controls`, so the viewer can unmute with one click rather than being left
/// with a dead black rectangle.
#[cfg(target_arch = "wasm32")]
fn attach_remote_stream(media_el: &web_sys::HtmlMediaElement, stream: &web_sys::MediaStream) {
    media_el.set_src_object(Some(stream));
    // `playsinline` is set on the element; iOS additionally needs it before
    // play() is called, which the rsx already guarantees.
    let el = media_el.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let Ok(promise) = el.play() else {
            return;
        };
        if let Err(err) = wasm_bindgen_futures::JsFuture::from(promise).await {
            // Only the autoplay policy (NotAllowedError) means "no sound until
            // a click". An AbortError is this play() being cut short by a new
            // source — switching the viewer to HLS does exactly that — and
            // muting on it left students silent after they had clicked Join.
            let name = js_sys::Reflect::get(&err, &"name".into())
                .ok()
                .and_then(|v| v.as_string());
            if name.as_deref() != Some("NotAllowedError") {
                return;
            }
            el.set_muted(true);
            if let Ok(retry) = el.play() {
                let _ = wasm_bindgen_futures::JsFuture::from(retry).await;
            }
        }
    });
}

/// Re-attach the main WHEP viewer to `url` (the breakout sub-room feed while
/// assigned, or the main-room feed on return / close), then wire the resulting
/// remote stream onto the `#live-room-main-video` element. No-op when the
/// session aggregate is absent (SSR) or `url` is empty.
fn reattach_main_whep(
    session: Option<Signal<crate::live_room_session::LiveRoomSession>>,
    url: &str,
    viewer_jwt: &str,
    ice_servers: &[crate::live_room_whep::IceServerConfig],
) {
    #[cfg(target_arch = "wasm32")]
    let Some(mut session_sig) = session
    else {
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    let Some(_) = session
    else {
        return;
    };
    if url.is_empty() {
        return;
    }
    let url = url.to_string();
    let viewer_jwt = viewer_jwt.to_string();
    let ice_servers = ice_servers.to_vec();
    spawn(async move {
        #[cfg(target_arch = "wasm32")]
        {
            // WHEP-negotiate WITHOUT holding a session-signal guard, then
            // install the viewer with a short synchronous swap (closing the
            // replaced viewer on its owned value).
            match crate::live_room_whep::view_with_ice(&url, &viewer_jwt, &ice_servers).await {
                Ok(viewer) => {
                    let prev = session_sig.write().set_main_viewer(viewer);
                    if let Some(mut prev) = prev {
                        wasm_bindgen_futures::spawn_local(async move {
                            let _ = prev.close().await;
                        });
                    }
                    // Wire the freshly-attached remote stream onto the main
                    // video element.
                    let stream = session_sig.read().main_remote_stream();
                    if let (Some(stream), Some(doc)) =
                        (stream, web_sys::window().and_then(|w| w.document()))
                    {
                        if let Some(el) = doc.get_element_by_id("live-room-main-video") {
                            use wasm_bindgen::JsCast;
                            if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                                attach_remote_stream(&media_el, &stream);
                            }
                        }
                    }
                }
                Err(e) => {
                    web_sys::console::error_1(
                        &format!("breakout re-attach_main failed: {e}").into(),
                    );
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Native attach is a free WebView-bridge call — no session state,
            // so nothing needs the signal guard.
            if let Err(error) =
                crate::live_room_native::view(crate::live_room_native::ViewRequest {
                    key: "main".into(),
                    url: url.clone(),
                    password: viewer_jwt.clone(),
                    element_id: "live-room-main-video".into(),
                    ice_servers: crate::live_room_native::map_ice_servers(&ice_servers),
                })
                .await
            {
                tracing::warn!(%error, "native breakout WHEP re-attach failed");
            }
        }
    });
}

/// Map socket-layer breakout rooms into the breakout component vocabulary.
/// Pure + cross-target so it is unit-testable on host and reusable by the
/// broadcast view.
pub(crate) fn map_socket_breakout_rooms(
    rooms: Vec<crate::live_room_socket::BreakoutRoom>,
) -> Vec<crate::breakout_rooms::BreakoutRoomView> {
    rooms
        .into_iter()
        .map(|r| crate::breakout_rooms::BreakoutRoomView {
            id: r.id,
            name: r.name,
            members: r.members,
        })
        .collect()
}

/// Map a socket-layer stroke into the whiteboard component vocabulary.
pub(crate) fn map_socket_stroke(
    stroke: crate::live_room_socket::WhiteboardStroke,
) -> crate::live_room_whiteboard::WhiteboardStroke {
    crate::live_room_whiteboard::WhiteboardStroke {
        id: stroke.id,
        points: stroke
            .points
            .into_iter()
            .map(|p| crate::live_room_whiteboard::WhiteboardPoint { x: p.x, y: p.y })
            .collect(),
        color: stroke.color,
        width: stroke.width,
        tool: match stroke.tool {
            crate::live_room_socket::WhiteboardTool::Pen => {
                crate::live_room_whiteboard::WhiteboardTool::Pen
            }
            crate::live_room_socket::WhiteboardTool::Eraser => {
                crate::live_room_whiteboard::WhiteboardTool::Eraser
            }
        },
        kind: {
            use crate::live_room_socket::WhiteboardKind as SK;
            use crate::live_room_whiteboard::WhiteboardKind as CK;
            match stroke.kind {
                SK::Freehand => CK::Freehand,
                SK::Line => CK::Line,
                SK::Rect => CK::Rect,
                SK::Ellipse => CK::Ellipse,
                SK::Arrow => CK::Arrow,
                SK::Text => CK::Text,
                SK::Image => CK::Image,
            }
        },
        text: stroke.text,
        asset_id: stroke.asset_id,
        author: stroke.author,
    }
}

// ---------------------------------------------------------------------------
// Private video-branch helpers (unchanged from Task 23 baseline)
// ---------------------------------------------------------------------------

fn render_webrtc(
    props: &LiveRoomViewProps,
    stage_tab: Signal<StageTab>,
    pip_hidden: Signal<bool>,
    ice_servers: Vec<crate::live_room_whep::IceServerConfig>,
) -> Element {
    let main_url = props.main_url.clone().unwrap_or_default();
    let screen_url = props.screen_url.clone().unwrap_or_default();
    let viewer_jwt = props.viewer_jwt.clone().unwrap_or_default();
    // Fallback targets, used only after the WebRTC connection fails. Browser
    // only: the native WebView path has no hls.js attach to fall back to.
    #[cfg(target_arch = "wasm32")]
    let props_hls_main = props.hls_main_url.clone();
    #[cfg(target_arch = "wasm32")]
    let props_hls_screen = props.hls_screen_url.clone();
    let waiting_for_stream = main_url.is_empty();

    // Surfaced when the WHEP attach fails (expired viewer token after sitting
    // in the lobby, backend restart invalidating the signer, ICE failure…).
    // Previously these errors only hit the console and the student stared at
    // a black rectangle. Retrying reloads the route, which re-joins and mints
    // a fresh viewer JWT.
    let mut video_error: Signal<Option<String>> = use_signal(|| None);

    #[cfg(target_arch = "wasm32")]
    let picture_in_picture_supported = true;
    #[cfg(not(target_arch = "wasm32"))]
    let native_capabilities = use_signal(|| None::<crate::live_room_native::NativeCapabilities>);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut capabilities = native_capabilities;
        use_future(move || async move {
            if let Ok(value) = crate::live_room_native::capabilities().await {
                capabilities.set(Some(value));
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let picture_in_picture_supported = native_capabilities
        .read()
        .as_ref()
        .is_some_and(|capabilities| capabilities.picture_in_picture);

    // When the route wraps us in a `LiveSessionShell`, hand the viewer off to
    // the session so it owns the WHEP connection and can close it on route
    // exit. Falls back to the legacy per-component spawn when the wrapper is
    // absent (e.g. SSR tests).
    // (Browser-only: the native attach is a free WebView-bridge call and
    // needs no session state.)
    #[cfg(target_arch = "wasm32")]
    let session = try_consume_context::<Signal<crate::live_room_session::LiveRoomSession>>();

    // Legacy-mount viewer storage: when no session shell owns the WHEP
    // viewer, keep it here for the component lifetime. Dropping it at the end
    // of the spawn task would immediately stop the remote tracks and DELETE
    // the egress — killing the feed it just attached.
    #[cfg(target_arch = "wasm32")]
    let legacy_viewer = use_hook(|| {
        std::rc::Rc::new(std::cell::RefCell::new(
            None::<crate::live_room_whep::WhepViewer>,
        ))
    });

    // Mapped up-front: the effect closure below takes ownership of the Rust
    // side list, and the native retry handler still needs it afterwards.
    #[cfg(not(target_arch = "wasm32"))]
    let retry_ice_servers = crate::live_room_native::map_ice_servers(&ice_servers);

    use_effect(move || {
        let main_url = main_url.clone();
        let screen_url = screen_url.clone();
        let viewer_jwt = viewer_jwt.clone();
        let ice_servers = ice_servers.clone();
        // Cloned per invocation like the URLs above: this closure is `FnMut`,
        // so moving the originals into the spawned task would leave nothing
        // for a second run. Only the browser path falls back to HLS.
        #[cfg(target_arch = "wasm32")]
        let props_hls_main = props_hls_main.clone();
        #[cfg(target_arch = "wasm32")]
        let props_hls_screen = props_hls_screen.clone();
        #[cfg(target_arch = "wasm32")]
        {
            let session = session;
            let legacy_viewer = legacy_viewer.clone();
            wasm_bindgen_futures::spawn_local(async move {
                if main_url.is_empty() {
                    return;
                }
                // Raised by `fall_back_to_hls` once hls.js owns this viewer's
                // surfaces; the screen loop below reads it.
                let on_hls = std::rc::Rc::new(std::cell::Cell::new(false));
                // Warm the HLS players alongside the WebRTC attempt (prewarmHls
                // in feature-loader.js). Through the edge, the WHEP exchange is
                // itself a ~1s round trip and the HLS playlists and first
                // fragment are several more, so starting both together is what
                // lets a viewer that has to switch find its picture already
                // fetched. Only a viewer with the connection watch below can
                // switch, so only it warms; the player script downloads in the
                // background while the offer is created and sent.
                if session.is_some() {
                    for (video_id, url) in [
                        ("live-room-main-video", &props_hls_main),
                        ("live-room-screen-video", &props_hls_screen),
                    ] {
                        if let Some(url) = url.as_deref().filter(|u| !u.is_empty()) {
                            let _ = prewarm_hls(video_id, url);
                        }
                    }
                }
                // WHEP-negotiate WITHOUT holding a session-signal guard, then
                // install the viewer with a short synchronous swap (closing
                // any replaced viewer on its owned value).
                let main_viewer = match crate::live_room_whep::view_with_ice(
                    &main_url,
                    &viewer_jwt,
                    &ice_servers,
                )
                .await
                {
                    Ok(viewer) => viewer,
                    Err(e) => {
                        cancel_hls_prewarms();
                        web_sys::console::error_1(&format!("attach_main failed: {e}").into());
                        video_error
                            .set(Some(format!("Couldn't connect to the video stream ({e})")));
                        return;
                    }
                };
                let prev_main = if let Some(mut session_sig) = session {
                    // Session-owned path: route exit / Drop closes the viewer.
                    session_sig.write().set_main_viewer(main_viewer)
                } else {
                    // Legacy mount: hold the viewer for the component lifetime.
                    legacy_viewer.borrow_mut().replace(main_viewer)
                };

                // Watch the connection, not just the handshake.
                //
                // A 201 from WHEP only means the SDP was exchanged. If no ICE
                // candidate pair is reachable — a student outside the media
                // server's network, where every advertised candidate is a
                // private or loopback address — the connection slides to
                // `failed` with nothing logged and nothing shown, and the
                // student stares at a loading state for the rest of the class.
                // Surface it as an error they can retry instead.
                if let Some(session_sig) = session {
                    let mut err = video_error;
                    let hls_main = props_hls_main.clone();
                    let hls_screen = props_hls_screen.clone();
                    let on_hls = on_hls.clone();
                    let relay = crate::live_room_whep::relay_configured(&ice_servers);
                    wasm_bindgen_futures::spawn_local(async move {
                        // Decide from what ICE reports, not from a fixed timer
                        // (see `webrtc_watch_step`). A student outside the media
                        // server's network gets no answer to a single
                        // connectivity check, and the browser would take ~30s to
                        // call that `failed`; such a viewer now moves to HLS
                        // within ~2s instead of watching a black stage for 12s.
                        // A viewer whose checks ARE answered is on its way to
                        // the low-latency feed and keeps waiting for it. The
                        // class itself is never torn down here.
                        let mut waited_ms = 0u32;
                        loop {
                            gloo_timers::future::TimeoutFuture::new(WEBRTC_WATCH_POLL_MS).await;
                            waited_ms = waited_ms.saturating_add(WEBRTC_WATCH_POLL_MS);
                            let Some(pc) = session_sig.read().main_viewer_pc() else {
                                // Viewer replaced or room torn down.
                                cancel_hls_prewarms();
                                return;
                            };
                            // Neither state is in this web-sys feature set; read
                            // the JS properties directly.
                            let read = |name: &str| {
                                js_sys::Reflect::get(&pc, &wasm_bindgen::JsValue::from_str(name))
                                    .ok()
                                    .and_then(|v| v.as_string())
                                    .unwrap_or_default()
                            };
                            match webrtc_watch_step(
                                &read("connectionState"),
                                &read("iceConnectionState"),
                                waited_ms,
                                relay,
                            ) {
                                WebrtcWatch::Connected => {
                                    // The low-latency path won: the warm HLS
                                    // players are not needed.
                                    cancel_hls_prewarms();
                                    err.set(None);
                                    return;
                                }
                                WebrtcWatch::FallBack => {
                                    fall_back_to_hls(&hls_main, &hls_screen, &on_hls, &mut err)
                                        .await;
                                    return;
                                }
                                WebrtcWatch::Wait => {}
                            }
                        }
                    });
                }
                if let Some(mut prev) = prev_main {
                    wasm_bindgen_futures::spawn_local(async move {
                        let _ = prev.close().await;
                    });
                }
                // Wire the main remote stream onto the <video> element. Until
                // this was added, the session-owned path attached the
                // WHEP viewer for lifecycle but never rendered the feed,
                // so the student saw a blank black video even when
                // signaling and ICE succeeded.
                let main_stream = match session.as_ref() {
                    Some(session_sig) => session_sig.read().main_remote_stream(),
                    None => legacy_viewer
                        .borrow()
                        .as_ref()
                        // Trait clone, NOT the inherent JS `MediaStream.clone()`
                        // that would snapshot the (still empty) track list —
                        // see `LiveRoomSession::same_stream_handle`.
                        .map(|v| Clone::clone(&v.remote_stream)),
                };
                if let (Some(stream), Some(doc)) =
                    (main_stream, web_sys::window().and_then(|w| w.document()))
                {
                    if let Some(el) = doc.get_element_by_id("live-room-main-video") {
                        use wasm_bindgen::JsCast;
                        if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                            attach_remote_stream(&media_el, &stream);
                        }
                    }
                }
                // Keep trying to pick up the screen feed for as long as the room
                // advertises one.
                //
                // This used to be a single attempt at join time. A teacher
                // almost never shares their screen in the first seconds of a
                // class, so the attempt landed while nothing was published,
                // MediaMTX answered 404, and the student gave up permanently —
                // when the share finally started they saw nothing at all, and
                // the only cure was reloading the page. Whether a student sees
                // the screen should not depend on them having joined after the
                // share began.
                //
                // Retrying costs one request every few seconds against a path
                // that answers 404 cheaply, and pauses while a share is attached.
                //
                // A viewer on HLS is left alone. WebRTC cannot connect for them
                // (that is why they fell back), and binding a WebRTC stream sets
                // the element's `srcObject`, which a <video> plays in preference
                // to the HLS player `fall_back_to_hls` attached. The share then
                // downloaded fine over HLS while the student stared at a black
                // screen for the rest of the class. hls.js already waits out the
                // 404s and picks every share up on its own.
                if !screen_url.is_empty() {
                    if let Some(mut session_sig) = session {
                        loop {
                            // Give up quietly if the room went away while waiting.
                            if web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.get_element_by_id("live-room-screen-video"))
                                .is_none()
                            {
                                break;
                            }
                            if on_hls.get() {
                                break;
                            }
                            // Probe cheaply first: a full subscription gathers ICE (TURN relay
                            // allocations included) before it can learn nothing is shared yet.
                            if !crate::live_room_whep::stream_available(&screen_url, &viewer_jwt).await {
                                gloo_timers::future::TimeoutFuture::new(5_000).await;
                                continue;
                            }
                            match crate::live_room_whep::view_with_ice(
                                &screen_url,
                                &viewer_jwt,
                                &ice_servers,
                            )
                            .await
                            {
                                Ok(mut screen_viewer) => {
                                    // The fallback can land while this handshake was
                                    // in flight; the same rule applies.
                                    if on_hls.get() {
                                        wasm_bindgen_futures::spawn_local(async move {
                                            let _ = screen_viewer.close().await;
                                        });
                                        break;
                                    }
                                    let prev_screen =
                                        session_sig.write().set_screen_viewer(screen_viewer);
                                    if let Some(mut prev) = prev_screen {
                                        wasm_bindgen_futures::spawn_local(async move {
                                            let _ = prev.close().await;
                                        });
                                    }
                                    let stream = session_sig.read().screen_remote_stream();
                                    if let (Some(stream), Some(doc)) =
                                        (stream, web_sys::window().and_then(|w| w.document()))
                                    {
                                        if let Some(el) =
                                            doc.get_element_by_id("live-room-screen-video")
                                        {
                                            use wasm_bindgen::JsCast;
                                            if let Ok(media_el) =
                                                el.dyn_into::<web_sys::HtmlMediaElement>()
                                            {
                                                attach_remote_stream(&media_el, &stream);
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    web_sys::console::debug_1(
                                        &format!("screen WHEP inactive or unavailable: {e}").into(),
                                    );
                                    // Nothing published yet — wait and look again.
                                    gloo_timers::future::TimeoutFuture::new(5_000).await;
                                    continue;
                                }
                            }
                            // Attached. Stay on this share until it ends, then look
                            // for the next one: MediaMTX closes every reader when the
                            // teacher stops sharing, and a single attach used to miss
                            // any later share until the page was reloaded. A brief
                            // `disconnected` is tolerated; it often recovers.
                            let mut disconnected_polls = 0u32;
                            loop {
                                gloo_timers::future::TimeoutFuture::new(2_000).await;
                                if on_hls.get() {
                                    break;
                                }
                                if web_sys::window()
                                    .and_then(|w| w.document())
                                    .and_then(|d| d.get_element_by_id("live-room-screen-video"))
                                    .is_none()
                                {
                                    break;
                                }
                                let Some(pc) = session_sig.read().screen_viewer_pc() else {
                                    break;
                                };
                                let state = js_sys::Reflect::get(
                                    &pc,
                                    &wasm_bindgen::JsValue::from_str("connectionState"),
                                )
                                .ok()
                                .and_then(|v| v.as_string())
                                .unwrap_or_default();
                                match state.as_str() {
                                    "failed" | "closed" => break,
                                    "disconnected" => {
                                        disconnected_polls += 1;
                                        if disconnected_polls >= 3 {
                                            break;
                                        }
                                    }
                                    _ => disconnected_polls = 0,
                                }
                            }
                            if on_hls.get() {
                                break;
                            }
                            // Clear the finished share so the stage hands back to
                            // the camera instead of freezing on its last frame.
                            if let Some(el) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.get_element_by_id("live-room-screen-video"))
                            {
                                use wasm_bindgen::JsCast;
                                if let Ok(media_el) = el.dyn_into::<web_sys::HtmlMediaElement>() {
                                    media_el.set_src_object(None);
                                }
                            }
                        }
                    }
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            spawn(async move {
                if main_url.is_empty() {
                    return;
                }
                // Native attach is a free WebView-bridge call — the session
                // aggregate holds no native state, so nothing here needs a
                // signal guard.
                let result = crate::live_room_native::view(crate::live_room_native::ViewRequest {
                    key: "main".into(),
                    url: main_url.clone(),
                    password: viewer_jwt.clone(),
                    element_id: "live-room-main-video".into(),
                    ice_servers: crate::live_room_native::map_ice_servers(&ice_servers),
                })
                .await;
                if result.is_ok() && !screen_url.is_empty() {
                    if let Err(error) =
                        crate::live_room_native::view(crate::live_room_native::ViewRequest {
                            key: "screen".into(),
                            url: screen_url,
                            password: viewer_jwt,
                            element_id: "live-room-screen-video".into(),
                            ice_servers: crate::live_room_native::map_ice_servers(&ice_servers),
                        })
                        .await
                    {
                        tracing::debug!(%error, "native screen WHEP feed is not active");
                    }
                }
                match result {
                    Ok(()) => video_error.set(None),
                    Err(error) => {
                        tracing::warn!(%error, "native WHEP attach failed");
                        video_error.set(Some(format!(
                            "Couldn't connect to the video stream ({error})"
                        )));
                    }
                }
            });
        }
    });

    if waiting_for_stream {
        return rsx! {
            div { class: "live-stage-surfaces",
                crate::live_room_health::StreamStateNotice {
                    state: crate::live_room_health::StreamNoticeState::Waiting,
                    title: "Waiting for stream".to_string(),
                    detail: "The teacher stream is not available yet.".to_string(),
                    on_retry: move |_| {},
                }
            }
        };
    }

    #[cfg(not(target_arch = "wasm32"))]
    let retry_main_url = props.main_url.clone().unwrap_or_default();
    #[cfg(not(target_arch = "wasm32"))]
    let retry_viewer_jwt = props.viewer_jwt.clone().unwrap_or_default();
    let error_overlay: Element = match video_error.read().as_ref() {
        Some(msg) => rsx! {
            div { class: "live-video-error",
                crate::live_room_health::StreamStateNotice {
                    state: crate::live_room_health::StreamNoticeState::Failed,
                    title: "Stream unavailable".to_string(),
                    detail: msg.clone(),
                    on_retry: move |_| {
                        #[cfg(target_arch = "wasm32")]
                        if let Some(win) = web_sys::window() {
                            let _ = win.location().reload();
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let mut error = video_error;
                            error.set(Some("Reconnecting to the video stream…".into()));
                            let main_url = retry_main_url.clone();
                            let viewer_jwt = retry_viewer_jwt.clone();
                            let ice_servers = retry_ice_servers.clone();
                            spawn(async move {
                                // Free WebView-bridge call — no session
                                // state, so no signal guard involved.
                                let result = crate::live_room_native::view(
                                    crate::live_room_native::ViewRequest {
                                        key: "main".into(),
                                        url: main_url,
                                        password: viewer_jwt,
                                        element_id: "live-room-main-video".into(),
                                        ice_servers,
                                    },
                                )
                                .await;
                                error.set(result.err().map(|message| format!(
                                    "Couldn't connect to the video stream ({message})"
                                )));
                            });
                        }
                    },
                }
            }
        },
        None => rsx! {},
    };

    let screen_present = !props.screen_url.clone().unwrap_or_default().is_empty();
    // Resolve the SHOWN tab once; the tab bar (Edit S2) uses this SAME value for
    // aria-selected so the announced tab and the visible surface never disagree.
    let active = match (*stage_tab.read(), screen_present) {
        (StageTab::Screen, false) => StageTab::Camera,
        (t, _) => t,
    };
    rsx! {
        // Container for the stage surfaces + the person video. A plain block on
        // Camera (the feed fills the stage width) and on the board tabs (the
        // parent `.live-stage-body` grid docks this whole wrapper beside the
        // board). On Screen it is itself a two-column grid, so the camera docks
        // beside the shared screen instead of covering part of it.
        div {
            class: match (active == StageTab::Screen, pip_hidden()) {
                (true, false) => "live-stage-surfaces live-stage-surfaces--docked",
                (true, true) => "live-stage-surfaces live-stage-surfaces--docked live-stage-surfaces--cam-hidden",
                (false, _) => "live-stage-surfaces",
            },
            {error_overlay}
            // Camera surface — display:none on non-Camera tabs. Holds NO
            // stream element (the person video lives in the sibling live-pip).
            div {
                class: if active.shows_camera() { "live-stage-surface live-stage-surface--camera live-stage-surface--active" } else { "live-stage-surface live-stage-surface--camera" },
                role: "tabpanel",
                id: "stage-panel-camera",
                "aria-labelledby": "stage-tab-camera",
            }
            // The SINGLE main-video element (the teacher feed the student sees).
            // Inline-large on Camera; on every other tab a panel docked beside
            // the shared screen or the board, never over them. One DOM node
            // always -> WHEP stream stays attached (Invariant B).
            div {
                class: match (active == StageTab::Camera, pip_hidden()) {
                    (true, _) => "live-pip",
                    (false, true) => "live-pip live-pip--docked live-pip--hidden",
                    (false, false) => "live-pip live-pip--docked",
                },
                if active != StageTab::Camera {
                    button {
                        r#type: "button",
                        class: "live-pip-toggle",
                        "aria-label": if pip_hidden() { "Show teacher video".to_string() } else { "Hide teacher video".to_string() },
                        title: if pip_hidden() { "Show teacher video".to_string() } else { "Hide teacher video".to_string() },
                        onclick: move |_| { let mut h = pip_hidden; let n = !h(); h.set(n); },
                        if pip_hidden() { "Show" } else { "Hide" }
                    }
                }
                // OS-level Picture-in-Picture. Hidden by CSS while the PiP is in
                // corner (--active) mode (OS-PiP from a thumbnail is nonsensical);
                // only usable on the inline Camera tab.
                button {
                    r#type: "button",
                    class: "live-pip-button",
                    disabled: !picture_in_picture_supported,
                    title: if picture_in_picture_supported {
                        "Pop the teacher video into a floating window"
                    } else {
                        "System picture-in-picture is unavailable on this device"
                    },
                    onclick: move |_| {
                        spawn(async {
                            let _ = crate::live_room_devices::request_picture_in_picture(
                                "live-room-main-video",
                            )
                            .await;
                        });
                    },
                    if picture_in_picture_supported { "Pop out video" } else { "PiP unavailable" }
                }
                video {
                    id: "live-room-main-video",
                    autoplay: true,
                    playsinline: true,
                    controls: true,
                    class: "live-video-main",
                }
            }
            // Screen surface — element stays mounted so its WHEP stream stays
            // attached; hidden via display:none when not the active tab.
            div {
                class: if active == StageTab::Screen { "live-stage-surface live-stage-surface--screen live-stage-surface--active" } else { "live-stage-surface live-stage-surface--screen" },
                role: "tabpanel",
                id: "stage-panel-screen",
                "aria-labelledby": "stage-tab-screen",
                video {
                    id: "live-room-screen-video",
                    autoplay: true,
                    muted: true,
                    playsinline: true,
                    controls: true,
                    class: "live-video-screen",
                }
            }
        }
    }
}

fn render_hls(props: &LiveRoomViewProps, stage_tab: Signal<StageTab>) -> Element {
    let main_url = props.main_url.clone().unwrap_or_default();
    // The screen share is a second MediaMTX path, delivered exactly like the
    // camera feed. Only the WebRTC path ever attached it, so on HLS — the
    // transport that survives a tunnel — a student watching a teacher share
    // their screen saw nothing at all.
    let screen_url = props.screen_url.clone().unwrap_or_default();
    let screen_present = !screen_url.is_empty();

    let main_url_for_effect = main_url.clone();
    use_effect(move || {
        let main_url = main_url_for_effect.clone();
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                if !main_url.is_empty() {
                    let _ = attach_hls("live-room-main-video", &main_url).await;
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            spawn(async move {
                if !main_url.is_empty() {
                    let _ = crate::live_room_native::attach_hls("live-room-main-video", &main_url)
                        .await;
                }
            });
        }
    });

    let screen_url_for_effect = screen_url.clone();
    use_effect(move || {
        let screen_url = screen_url_for_effect.clone();
        #[cfg(target_arch = "wasm32")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                if !screen_url.is_empty() {
                    let _ = attach_hls("live-room-screen-video", &screen_url).await;
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            spawn(async move {
                if !screen_url.is_empty() {
                    let _ =
                        crate::live_room_native::attach_hls("live-room-screen-video", &screen_url)
                            .await;
                }
            });
        }
    });

    // hls.js owns workers, timers and network requests. Tear it down when the
    // fallback surface unmounts instead of leaking work across route changes.
    #[cfg(target_arch = "wasm32")]
    use_drop(move || {
        detach_hls("live-room-main-video");
        detach_hls("live-room-screen-video");
    });
    #[cfg(not(target_arch = "wasm32"))]
    use_drop(move || {
        spawn(async {
            let _ = crate::live_room_native::detach_hls("live-room-main-video").await;
            let _ = crate::live_room_native::detach_hls("live-room-screen-video").await;
        });
    });

    if main_url.is_empty() {
        return rsx! {
            div { class: "live-stage-surfaces",
                crate::live_room_health::StreamStateNotice {
                    state: crate::live_room_health::StreamNoticeState::Waiting,
                    title: "Waiting for stream".to_string(),
                    detail: "The class stream is not available yet.".to_string(),
                    on_retry: move |_| {},
                }
            }
        };
    }

    rsx! {
        // HLS has no PiP; each feed is wrapped in its own surface so the inactive
        // one is display:none'd rather than overlaid — hiding it keeps hls.js and
        // its audio alive (Invariant B) instead of tearing the stream down.
        div { class: "live-stage-surfaces",
            div {
                class: if stage_tab.read().shows_camera() { "live-stage-surface live-stage-surface--camera live-stage-surface--active" } else { "live-stage-surface live-stage-surface--camera" },
                role: "tabpanel",
                id: "stage-panel-camera",
                "aria-labelledby": "stage-tab-camera",
                video {
                    id: "live-room-main-video",
                    autoplay: true,
                    playsinline: true,
                    controls: true,
                    class: "live-video-main",
                }
            }
            // Screen-share surface. Mounted whenever the session advertises a
            // screen URL so hls.js can buffer it before the student switches
            // tabs; the tab itself stays disabled until then.
            if screen_present {
                div {
                    class: if *stage_tab.read() == StageTab::Screen { "live-stage-surface live-stage-surface--screen live-stage-surface--active" } else { "live-stage-surface live-stage-surface--screen" },
                    role: "tabpanel",
                    id: "stage-panel-screen",
                    "aria-labelledby": "stage-tab-screen",
                    video {
                        id: "live-room-screen-video",
                        autoplay: true,
                        muted: true,
                        playsinline: true,
                        controls: true,
                        class: "live-video-screen",
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_room_socket::BreakoutRoom as WireRoom;
    use crate::live_room_whep::{IceServerConfig, SessionIceServers};

    fn chat_message(id: usize) -> ChatMessage {
        ChatMessage {
            id: id.to_string(),
            sender_display_name: "u".into(),
            body: "hello".into(),
            created_at: "now".into(),
            deleted: false,
        }
    }

    #[test]
    fn webrtc_watch_settles_as_soon_as_the_peer_connects_or_fails() {
        assert_eq!(
            webrtc_watch_step("connected", "connected", 250, false),
            WebrtcWatch::Connected
        );
        for state in ["failed", "closed"] {
            assert_eq!(
                webrtc_watch_step(state, "failed", 250, false),
                WebrtcWatch::FallBack,
                "{state} must switch to HLS at once"
            );
        }
    }

    #[test]
    fn webrtc_watch_moves_an_unreachable_viewer_to_hls_within_the_grace() {
        // No connectivity check answered: a student outside the media server's
        // network. They used to wait 12s; now the grace decides.
        for ice in ["new", "checking", "disconnected"] {
            assert_eq!(
                webrtc_watch_step(
                    "connecting",
                    ice,
                    WEBRTC_NO_PATH_GRACE_MS - WEBRTC_WATCH_POLL_MS,
                    false
                ),
                WebrtcWatch::Wait
            );
            assert_eq!(
                webrtc_watch_step("connecting", ice, WEBRTC_NO_PATH_GRACE_MS, false),
                WebrtcWatch::FallBack,
                "ice={ice}"
            );
        }
        // The point of the change: never back to a multi-second blind wait.
        const _: () = assert!(WEBRTC_NO_PATH_GRACE_MS <= 2_000);
    }

    #[test]
    fn webrtc_watch_gives_a_turn_relay_time_to_allocate() {
        assert_eq!(
            webrtc_watch_step("connecting", "checking", WEBRTC_NO_PATH_GRACE_MS, true),
            WebrtcWatch::Wait
        );
        assert_eq!(
            webrtc_watch_step("connecting", "checking", WEBRTC_NO_PATH_GRACE_TURN_MS, true),
            WebrtcWatch::FallBack
        );
    }

    #[test]
    fn webrtc_watch_keeps_a_viewer_that_found_a_path_on_webrtc() {
        // A check was answered (ICE connected/completed) and only DTLS is
        // outstanding: never push such a viewer onto the high-latency path early.
        for ice in ["connected", "completed"] {
            assert_eq!(
                webrtc_watch_step("connecting", ice, WEBRTC_NO_PATH_GRACE_TURN_MS, false),
                WebrtcWatch::Wait
            );
            assert_eq!(
                webrtc_watch_step(
                    "connecting",
                    ice,
                    WEBRTC_ESTABLISH_LIMIT_MS - WEBRTC_WATCH_POLL_MS,
                    true
                ),
                WebrtcWatch::Wait
            );
            assert_eq!(
                webrtc_watch_step("connecting", ice, WEBRTC_ESTABLISH_LIMIT_MS, false),
                WebrtcWatch::FallBack
            );
        }
    }

    #[test]
    fn relay_is_detected_from_turn_urls_only() {
        let stun = IceServerConfig {
            urls: vec!["stun:stun.l.google.com:19302".into()],
            username: None,
            credential: None,
        };
        let turn = |url: &str| IceServerConfig {
            urls: vec![url.into()],
            username: Some("u".into()),
            credential: Some("c".into()),
        };
        assert!(!crate::live_room_whep::relay_configured(
            std::slice::from_ref(&stun)
        ));
        assert!(crate::live_room_whep::relay_configured(&[
            stun.clone(),
            turn("turn:turn.example.com:3478?transport=udp")
        ]));
        assert!(crate::live_room_whep::relay_configured(&[turn(
            " TURNS:turn.example.com:443"
        )]));
        // Nothing handed down and no registry on the host: STUN-only defaults.
        assert!(!crate::live_room_whep::relay_configured(&[]));
    }

    #[test]
    fn trim_chat_messages_is_a_noop_under_the_cap() {
        let mut messages: Vec<ChatMessage> = (0..MAX_CHAT_MESSAGES).map(chat_message).collect();
        trim_chat_messages(&mut messages);
        assert_eq!(messages.len(), MAX_CHAT_MESSAGES);
        assert_eq!(messages[0].id, "0");
    }

    #[test]
    fn trim_chat_messages_drops_the_oldest_over_the_cap() {
        let mut messages: Vec<ChatMessage> =
            (0..MAX_CHAT_MESSAGES + 10).map(chat_message).collect();
        trim_chat_messages(&mut messages);
        assert_eq!(messages.len(), MAX_CHAT_MESSAGES);
        // The ten oldest are gone; the newest is still last.
        assert_eq!(messages[0].id, "10");
        assert_eq!(
            messages[MAX_CHAT_MESSAGES - 1].id,
            (MAX_CHAT_MESSAGES + 9).to_string()
        );
    }

    fn turn_server() -> IceServerConfig {
        IceServerConfig {
            urls: vec!["turn:turn.example.org:3478".into()],
            username: Some("u".into()),
            credential: Some("c".into()),
        }
    }

    #[test]
    fn pick_ice_servers_is_empty_without_props_or_context() {
        assert!(pick_ice_servers(&[], None).is_empty());
    }

    #[test]
    fn pick_ice_servers_falls_back_to_the_route_context() {
        let picked = pick_ice_servers(&[], Some(SessionIceServers(vec![turn_server()])));
        assert_eq!(picked, vec![turn_server()]);
    }

    #[test]
    fn pick_ice_servers_prefers_the_explicit_prop() {
        let from_props = IceServerConfig {
            urls: vec!["stun:stun.example.org:3478".into()],
            username: None,
            credential: None,
        };
        let picked = pick_ice_servers(
            std::slice::from_ref(&from_props),
            Some(SessionIceServers(vec![turn_server()])),
        );
        assert_eq!(picked, vec![from_props]);
    }

    #[test]
    fn map_socket_breakout_rooms_preserves_fields() {
        let wire = vec![
            WireRoom {
                id: "r1".into(),
                name: "Group 1".into(),
                members: vec!["u1".into(), "u2".into()],
            },
            WireRoom {
                id: "r2".into(),
                name: "Group 2".into(),
                members: vec![],
            },
        ];
        let view = map_socket_breakout_rooms(wire);
        assert_eq!(view.len(), 2);
        assert_eq!(view[0].id, "r1");
        assert_eq!(view[0].name, "Group 1");
        assert_eq!(view[0].members.len(), 2);
        assert!(view[1].members.is_empty());
    }

    // -- End-of-class countdown + warning -----------------------------------

    use crate::live_room_session::SessionEndControl;

    fn end_control(iso: &str, extended: i32) -> SessionEndControl {
        SessionEndControl {
            auto_end_at: Some(iso.to_string()),
            extended_minutes: extended,
        }
    }

    #[test]
    fn pick_end_control_defaults_to_no_deadline() {
        let picked = pick_end_control(None, None);
        assert_eq!(picked, SessionEndControl::default());
        assert!(picked.auto_end_at.is_none(), "no deadline => no countdown");
    }

    #[test]
    fn pick_end_control_falls_back_to_the_route_context() {
        let ctx = end_control("2026-09-12T13:00:00Z", 30);
        assert_eq!(pick_end_control(None, Some(ctx.clone())), ctx);
    }

    #[test]
    fn pick_end_control_prefers_the_explicit_prop() {
        let from_props = end_control("2026-09-12T14:00:00Z", 0);
        let from_context = end_control("2026-09-12T13:00:00Z", 30);
        assert_eq!(
            pick_end_control(Some(from_props.clone()), Some(from_context)),
            from_props
        );
    }

    #[test]
    fn end_warning_message_says_minutes_with_correct_plural() {
        assert_eq!(
            end_warning_message(300),
            "This class ends in about 5 minutes."
        );
        assert_eq!(
            end_warning_message(60),
            "This class ends in about 1 minute."
        );
        assert_eq!(
            end_warning_message(119),
            "This class ends in about 1 minute."
        );
    }

    #[test]
    fn end_warning_message_avoids_zero_minutes() {
        // A truncating "about 0 minutes" would read as a bug.
        assert_eq!(
            end_warning_message(59),
            "This class ends in less than a minute."
        );
        assert_eq!(
            end_warning_message(0),
            "This class ends in less than a minute."
        );
        assert_eq!(
            end_warning_message(-10),
            "This class ends in less than a minute."
        );
    }

    #[test]
    fn extend_error_message_explains_the_ceiling_instead_of_failing() {
        let message = extend_error_message(&crate::api::ApiError::Status(
            422,
            "extension_limit_reached".into(),
        ));
        assert!(message.contains("480"), "got: {message}");
        assert!(!message.contains("422"), "raw status leaked: {message}");
    }

    #[test]
    fn extend_error_message_covers_forbidden_and_generic_failures() {
        assert!(
            extend_error_message(&crate::api::ApiError::Status(403, String::new()))
                .contains("permission"),
        );
        let network = extend_error_message(&crate::api::ApiError::Network("offline".into()));
        assert!(
            network.starts_with("Couldn't extend the class"),
            "{network}"
        );
    }

    /// A session with no `auto_end_at` renders no countdown at all — not a
    /// dash, not an empty chip.
    #[test]
    fn countdown_renders_nothing_without_a_deadline() {
        fn app() -> Element {
            rsx! { SessionCountdown { auto_end_at: None } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(!html.contains("Ends in"), "unexpected countdown: {html}");
        assert!(
            !html.contains("live-room-ends-in"),
            "unexpected placeholder: {html}"
        );
    }

    /// An unparseable deadline degrades to "no countdown" rather than to a
    /// broken one.
    #[test]
    fn countdown_renders_nothing_for_an_unparseable_deadline() {
        fn app() -> Element {
            rsx! { SessionCountdown { auto_end_at: Some("whenever".to_string()) } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(!html.contains("Ends in"), "unexpected countdown: {html}");
    }

    #[test]
    fn countdown_renders_remaining_time_for_a_future_deadline() {
        fn app() -> Element {
            let deadline = (chrono::Utc::now() + chrono::Duration::seconds(600)).to_rfc3339();
            rsx! { SessionCountdown { auto_end_at: Some(deadline) } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Ends in"), "countdown missing: {html}");
        // 600s left => "09:5x" or "10:00" depending on where the second fell.
        assert!(
            html.contains("Ends in 09:5") || html.contains("Ends in 10:00"),
            "unexpected remaining time: {html}"
        );
    }

    /// A deadline in the past clamps to 00:00 instead of counting upward.
    #[test]
    fn countdown_clamps_a_past_deadline() {
        fn app() -> Element {
            let deadline = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
            rsx! { SessionCountdown { auto_end_at: Some(deadline) } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Ends in 00:00"), "got: {html}");
    }

    #[derive(Props, Clone, PartialEq)]
    struct EndWarningHarnessProps {
        is_staff: bool,
        extended_minutes: i32,
    }

    /// The banner calls `use_context::<Signal<ApiContext>>()` for the extend
    /// request, so the harness must provide one exactly like the route does.
    #[allow(non_snake_case)]
    fn EndWarningHarness(props: EndWarningHarnessProps) -> Element {
        use_context_provider(|| {
            Signal::new(crate::api::ApiContext {
                base_url: "http://localhost:8080".into(),
                id_token: "ssr-test-token".into(),
            })
        });
        rsx! {
            SessionEndWarning {
                session_id: "00000000-0000-0000-0000-000000000000".to_string(),
                seconds_remaining: 300,
                extended_minutes: props.extended_minutes,
                is_staff: props.is_staff,
            }
        }
    }

    fn render_end_warning(is_staff: bool, extended_minutes: i32) -> String {
        let mut vdom = VirtualDom::new_with_props(
            EndWarningHarness,
            EndWarningHarnessProps {
                is_staff,
                extended_minutes,
            },
        );
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    /// Students get the notice and nothing else: never a control they cannot
    /// use.
    #[test]
    fn end_warning_is_informational_for_students() {
        let html = render_end_warning(false, 0);
        assert!(
            html.contains("This class ends in about 5 minutes."),
            "got: {html}"
        );
        assert!(!html.contains("Extend"), "student saw Extend: {html}");
        assert!(!html.contains("End now"), "student saw End now: {html}");
    }

    #[test]
    fn end_warning_offers_staff_extend_and_end_now() {
        let html = render_end_warning(true, 0);
        assert!(html.contains("Extend 15 min"), "got: {html}");
        assert!(html.contains("End now"), "got: {html}");
        // `disabled` is an HTML boolean attribute, and dioxus-ssr OMITS those
        // entirely when falsy (see `BOOL_ATTRS` / `truthy` in its renderer) —
        // it never writes `disabled=false`. So "enabled" is the ABSENCE of the
        // attribute, not a false value.
        assert!(
            !html.contains("disabled"),
            "extend should be available below the ceiling: {html}"
        );
        assert!(
            !html.contains("already been extended by the maximum"),
            "ceiling note shown below the ceiling: {html}"
        );
    }

    /// At the per-session ceiling the control is disabled rather than firing a
    /// request the server would answer with 422 — and staff are told why.
    #[test]
    fn end_warning_disables_extend_at_the_ceiling() {
        let html = render_end_warning(true, crate::live_room_session::MAX_EXTENSION_MINUTES);
        assert!(html.contains("Extend 15 min"), "got: {html}");
        assert!(
            html.contains("disabled=true"),
            "extend not disabled: {html}"
        );
        assert!(
            html.contains("already been extended by the maximum 480 minutes"),
            "got: {html}"
        );
    }

    #[test]
    fn breakout_banner_renders_when_state_open_and_assigned() {
        // SSR smoke test: a state seeded with an open breakout + this client's
        // assignment renders the banner with the room name.
        fn app() -> Element {
            let mut bk = crate::breakout_rooms::BreakoutClientState::default();
            bk.on_opened(vec![crate::breakout_rooms::BreakoutRoomView {
                id: "r1".into(),
                name: "Group 1".into(),
                members: vec!["u1".into()],
            }]);
            bk.on_my_assignment(Some("r1".into()), "Group 1".into(), "url".into());
            rsx! { crate::breakout_rooms::BreakoutBanner { state: bk } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Group 1"), "room name missing: {html}");
    }
}

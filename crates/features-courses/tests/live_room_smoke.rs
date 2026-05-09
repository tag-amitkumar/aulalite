// crates/features-courses/tests/live_room_smoke.rs
//! SSR smoke tests confirm that LiveRoomShell, LiveRoomLobby, and
//! LiveRoomView render expected text/HTML for each branch.

use dioxus::prelude::*;
use features_courses::live_room_shell::{
    LiveRoomShell, LiveRoomShellProps, CallerRole, SessionStatus,
};

fn render_shell(role: CallerRole, status: SessionStatus) -> String {
    let props = LiveRoomShellProps {
        session_id: "00000000-0000-0000-0000-000000000000".to_string(),
        course_slug: "test-course".to_string(),
        caller_role: role,
        status,
        course_title: "Algebra 1".to_string(),
        instructor_name: Some("Ms. Smith".to_string()),
        scheduled_starts_at_iso: "2026-05-08T18:00:00Z".to_string(),
        transport_mode: "webrtc".to_string(),
        viewer_jwt: Some("dummy.jwt.value".to_string()),
        main_url: Some("http://localhost:8889/aula/x/y/z/whep".to_string()),
        screen_url: None,
    };
    let mut vdom = VirtualDom::new_with_props(LiveRoomShell, props);
    vdom.rebuild_in_place();
    dioxus_ssr::render(&vdom)
}

#[test]
fn lobby_renders_class_will_begin() {
    let html = render_shell(CallerRole::Student, SessionStatus::Scheduled);
    assert!(html.contains("Class will begin shortly"), "got: {html}");
    assert!(html.contains("Algebra 1"), "got: {html}");
    assert!(html.contains("Ms. Smith"), "got: {html}");
}

#[test]
fn live_renders_video_tag_for_webrtc() {
    let html = render_shell(CallerRole::Student, SessionStatus::Live);
    assert!(html.contains("live-video-main"), "got: {html}");
    assert!(html.contains("● LIVE"), "got: {html}");
}

#[test]
fn ended_renders_ended_message_for_any_role() {
    let html_t = render_shell(CallerRole::Teacher, SessionStatus::Ended);
    let html_s = render_shell(CallerRole::Student, SessionStatus::Ended);
    assert!(html_t.contains("Class has ended"), "got: {html_t}");
    assert!(html_s.contains("Class has ended"), "got: {html_s}");
}

#[test]
fn cancelled_renders_cancelled_message() {
    let html = render_shell(CallerRole::Student, SessionStatus::Cancelled);
    assert!(html.contains("Class was cancelled"), "got: {html}");
}

#[test]
fn teacher_scheduled_renders_broadcast_with_go_live() {
    let html = render_shell(CallerRole::Teacher, SessionStatus::Scheduled);
    assert!(html.contains("Go Live"), "got: {html}");
    assert!(html.contains("Broadcast"), "got: {html}");
}

//! Ephemeral whiteboard reducer and SVG component for live rooms.

use dioxus::events::MouseEvent;
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

pub const MAX_STROKES: usize = 256;
pub const MAX_POINTS_PER_STROKE: usize = 512;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WhiteboardTool {
    #[default]
    Pen,
    Eraser,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct WhiteboardPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct WhiteboardStroke {
    pub id: String,
    pub points: Vec<WhiteboardPoint>,
    pub color: String,
    pub width: f32,
    pub tool: WhiteboardTool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct WhiteboardState {
    pub strokes: Vec<WhiteboardStroke>,
    pub active_stroke: Option<WhiteboardStroke>,
    pub tool: WhiteboardTool,
    pub color: String,
    pub width: f32,
}

impl Default for WhiteboardState {
    fn default() -> Self {
        Self {
            strokes: Vec::new(),
            active_stroke: None,
            tool: WhiteboardTool::Pen,
            color: "#111827".to_string(),
            width: 4.0,
        }
    }
}

pub fn append_stroke(state: &mut WhiteboardState, stroke: WhiteboardStroke) -> Result<(), String> {
    validate_stroke(&stroke)?;
    if state.strokes.len() >= MAX_STROKES {
        return Err("clear the board before adding more strokes".to_string());
    }
    state.strokes.push(stroke);
    Ok(())
}

pub fn clear_board(state: &mut WhiteboardState) {
    state.strokes.clear();
    state.active_stroke = None;
}

pub fn validate_stroke(stroke: &WhiteboardStroke) -> Result<(), String> {
    if stroke.id.trim().is_empty() || stroke.id.len() > 96 {
        return Err("stroke id is invalid".to_string());
    }
    if stroke.points.len() < 2 {
        return Err("stroke must contain at least two points".to_string());
    }
    if stroke.points.len() > MAX_POINTS_PER_STROKE {
        return Err("stroke contains too many points".to_string());
    }

    let color = stroke.color.as_bytes();
    let hex = color.strip_prefix(b"#").unwrap_or_default();
    if !matches!(hex.len(), 3 | 6 | 8) || !hex.iter().all(u8::is_ascii_hexdigit) {
        return Err("stroke color is invalid".to_string());
    }

    if !stroke.width.is_finite() || stroke.width < 1.0 || stroke.width > 32.0 {
        return Err("stroke width is invalid".to_string());
    }

    for point in &stroke.points {
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err("stroke point is invalid".to_string());
        }
        if !(0.0..=1.0).contains(&point.x) || !(0.0..=1.0).contains(&point.y) {
            return Err("stroke point is outside the board".to_string());
        }
    }

    Ok(())
}

/// Teacher pen palette. Ink, oxblood, navy, green, gold — the brand ramps.
pub const PEN_COLORS: [&str; 5] = ["#111827", "#b8324a", "#2d5f88", "#2f6b45", "#b08842"];

/// Pen width presets (Fine / Medium / Bold).
pub const PEN_WIDTHS: [(f32, &str); 3] = [(2.5, "Fine"), (4.0, "Medium"), (8.0, "Bold")];

/// Eraser strokes paint with the board surface color at a wider gauge.
pub const ERASER_WIDTH_FACTOR: f32 = 3.0;

fn points_attr(points: &[WhiteboardPoint]) -> String {
    points
        .iter()
        .map(|point| {
            format!(
                "{:.1},{:.1}",
                point.x.clamp(0.0, 1.0) * 1000.0,
                point.y.clamp(0.0, 1.0) * 600.0
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalize a mouse position to 0..1 board coordinates using the rendered
/// canvas size. Dividing by the SVG viewBox (1000×600) instead — as this did
/// originally — distorts strokes on every viewport whose rendered size
/// differs from the viewBox: a teacher drawing at the right edge of a 640px
/// canvas produced x=0.64, which students saw as a stroke stopping at 64%.
fn event_point(evt: &MouseEvent, canvas_size: (f64, f64)) -> WhiteboardPoint {
    let position = evt.element_coordinates();
    let (w, h) = canvas_size;
    let w = if w > 1.0 { w } else { 1000.0 };
    let h = if h > 1.0 { h } else { 600.0 };
    WhiteboardPoint {
        x: ((position.x / w) as f32).clamp(0.0, 1.0),
        y: ((position.y / h) as f32).clamp(0.0, 1.0),
    }
}

/// Remove a stroke by id (server `whiteboard_stroke_removed`, teacher undo).
pub fn remove_stroke(state: &mut WhiteboardState, stroke_id: &str) {
    state.strokes.retain(|s| s.id != stroke_id);
}

/// Replace the board with a server snapshot (socket hydration for late
/// joiners / reconnects). Strokes beyond the cap are dropped oldest-first.
pub fn apply_snapshot(state: &mut WhiteboardState, mut strokes: Vec<WhiteboardStroke>) {
    strokes.retain(|s| validate_stroke(s).is_ok());
    let len = strokes.len();
    if len > MAX_STROKES {
        strokes.drain(..len - MAX_STROKES);
    }
    state.strokes = strokes;
    state.active_stroke = None;
}

fn sync_board_from_props(
    board: &mut WhiteboardState,
    last_props: &mut WhiteboardState,
    incoming: &WhiteboardState,
) {
    if last_props != incoming {
        *board = incoming.clone();
        *last_props = incoming.clone();
    }
}

fn finish_active_stroke(
    state: &mut WhiteboardState,
    release_point: WhiteboardPoint,
) -> Option<WhiteboardStroke> {
    let mut stroke = state.active_stroke.take()?;
    stroke.points.push(release_point);
    if append_stroke(state, stroke.clone()).is_ok() {
        Some(stroke)
    } else {
        None
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomWhiteboardProps {
    pub state: WhiteboardState,
    pub is_teacher: bool,
    pub on_emit_stroke: EventHandler<WhiteboardStroke>,
    pub on_clear: EventHandler<()>,
    /// Teacher undo: ask the server to drop the most recent stroke. The
    /// removal lands back as a `whiteboard_stroke_removed` event.
    #[props(default)]
    pub on_undo: EventHandler<()>,
}

#[allow(non_snake_case)]
pub fn LiveRoomWhiteboard(props: LiveRoomWhiteboardProps) -> Element {
    let mut board = use_signal(|| props.state.clone());
    let mut last_props = use_signal(|| props.state.clone());

    // Tool preferences are purely local UI state — kept out of `board` so a
    // props sync (which carries the default tool/color) can't reset the
    // teacher's selection mid-class.
    let mut tool = use_signal(WhiteboardTool::default);
    let mut color = use_signal(|| PEN_COLORS[0].to_string());
    let mut width = use_signal(|| PEN_WIDTHS[1].0);

    // Rendered canvas size, captured at mount, used to normalize mouse
    // positions (see `event_point`). The viewBox stays 1000×600 for drawing.
    let mut canvas_size = use_signal(|| (1000.0_f64, 600.0_f64));

    let incoming_state = props.state.clone();
    use_effect(move || {
        board.with_mut(|state| {
            last_props.with_mut(|last| sync_board_from_props(state, last, &incoming_state));
        });
    });

    let on_clear = props.on_clear;
    let clear = move |_| {
        board.with_mut(clear_board);
        on_clear.call(());
    };

    let on_undo = props.on_undo;
    let undo = move |_| {
        on_undo.call(());
    };

    let start_stroke = move |evt: MouseEvent| {
        if !props.is_teacher {
            return;
        }
        let point = event_point(&evt, *canvas_size.read());
        let stroke_tool = tool.read().clone();
        let stroke_width = match stroke_tool {
            WhiteboardTool::Pen => *width.read(),
            WhiteboardTool::Eraser => (*width.read() * ERASER_WIDTH_FACTOR).min(32.0),
        };
        board.with_mut(|state| {
            state.active_stroke = Some(WhiteboardStroke {
                id: uuid::Uuid::new_v4().to_string(),
                points: vec![point],
                color: color.read().clone(),
                width: stroke_width,
                tool: stroke_tool,
            });
        });
    };

    let extend_stroke = move |evt: MouseEvent| {
        if !props.is_teacher {
            return;
        }
        let point = event_point(&evt, *canvas_size.read());
        board.with_mut(|state| {
            if let Some(stroke) = state.active_stroke.as_mut() {
                if stroke.points.len() < MAX_POINTS_PER_STROKE {
                    stroke.points.push(point);
                }
            }
        });
    };

    let on_emit_stroke = props.on_emit_stroke;
    let finish_stroke = move |evt: MouseEvent| {
        if !props.is_teacher {
            return;
        }
        let release_point = event_point(&evt, *canvas_size.read());
        let finalized = board.with_mut(|state| finish_active_stroke(state, release_point));
        if let Some(stroke) = finalized {
            on_emit_stroke.call(stroke);
        }
    };

    let cancel_stroke = move |_| {
        if props.is_teacher {
            board.with_mut(|state| state.active_stroke = None);
        }
    };

    let rendered_strokes = board.with(|state| {
        let mut strokes = state.strokes.clone();
        if let Some(active) = &state.active_stroke {
            strokes.push(active.clone());
        }
        strokes
    });

    let current_tool = tool.read().clone();
    let current_color = color.read().clone();
    let current_width = *width.read();

    rsx! {
        section { class: "live-room-whiteboard live-panel",
            div { class: "live-panel-header",
                h3 { class: "live-panel-title", "Whiteboard" }
            }
            if props.is_teacher {
                div { class: "whiteboard-toolbar", role: "toolbar", "aria-label": "Whiteboard tools",
                    div { class: "whiteboard-toolbar-group", "aria-label": "Pen color",
                        for swatch in PEN_COLORS {
                            button {
                                r#type: "button",
                                class: if swatch == current_color && current_tool == WhiteboardTool::Pen {
                                    "whiteboard-swatch whiteboard-swatch--active"
                                } else {
                                    "whiteboard-swatch"
                                },
                                style: "--swatch-color: {swatch};",
                                title: "Pen color {swatch}",
                                onclick: move |_| {
                                    color.set(swatch.to_string());
                                    tool.set(WhiteboardTool::Pen);
                                },
                            }
                        }
                    }
                    div { class: "whiteboard-toolbar-group", "aria-label": "Pen width",
                        for (preset, label) in PEN_WIDTHS {
                            button {
                                r#type: "button",
                                class: if (preset - current_width).abs() < f32::EPSILON {
                                    "whiteboard-width whiteboard-width--active"
                                } else {
                                    "whiteboard-width"
                                },
                                title: "{label} stroke",
                                onclick: move |_| width.set(preset),
                                span {
                                    class: "whiteboard-width-dot",
                                    style: "--dot-size: {preset * 1.5}px;",
                                }
                            }
                        }
                    }
                    div { class: "whiteboard-toolbar-group", "aria-label": "Tool",
                        button {
                            r#type: "button",
                            class: if current_tool == WhiteboardTool::Eraser {
                                "whiteboard-tool whiteboard-tool--active"
                            } else {
                                "whiteboard-tool"
                            },
                            onclick: move |_| {
                                let next = if *tool.read() == WhiteboardTool::Eraser {
                                    WhiteboardTool::Pen
                                } else {
                                    WhiteboardTool::Eraser
                                };
                                tool.set(next);
                            },
                            "Eraser"
                        }
                    }
                    div { class: "whiteboard-toolbar-spacer" }
                    button {
                        r#type: "button",
                        class: "whiteboard-tool",
                        onclick: undo,
                        "Undo"
                    }
                    button {
                        r#type: "button",
                        class: "whiteboard-clear",
                        onclick: clear,
                        "Clear"
                    }
                }
            }
            svg {
                class: "whiteboard-canvas",
                view_box: "0 0 1000 600",
                preserve_aspect_ratio: "none",
                role: "img",
                "aria-label": "Live whiteboard",
                onmounted: move |evt| {
                    spawn(async move {
                        if let Ok(rect) = evt.data().get_client_rect().await {
                            let (w, h) = (rect.size.width, rect.size.height);
                            if w > 1.0 && h > 1.0 {
                                canvas_size.set((w, h));
                            }
                        }
                    });
                },
                onmousedown: start_stroke,
                onmousemove: extend_stroke,
                onmouseup: finish_stroke,
                onmouseleave: cancel_stroke,
                for stroke in rendered_strokes.iter() {
                    {
                        let id = stroke.id.clone();
                        let points = points_attr(&stroke.points);
                        let color = stroke.color.clone();
                        let width = stroke.width.to_string();
                        let class = if matches!(stroke.tool, WhiteboardTool::Eraser) {
                            "whiteboard-stroke whiteboard-stroke--eraser"
                        } else {
                            "whiteboard-stroke"
                        };
                        rsx! {
                            polyline {
                                key: "{id}",
                                class: "{class}",
                                points: "{points}",
                                fill: "none",
                                stroke: "{color}",
                                stroke_width: "{width}",
                                stroke_linecap: "round",
                                stroke_linejoin: "round",
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_stroke() -> WhiteboardStroke {
        WhiteboardStroke {
            id: "stroke-1".to_string(),
            points: vec![
                WhiteboardPoint { x: 0.1, y: 0.2 },
                WhiteboardPoint { x: 0.3, y: 0.4 },
            ],
            color: "#111827".to_string(),
            width: 4.0,
            tool: WhiteboardTool::Pen,
        }
    }

    #[test]
    fn live_room_whiteboard_validates_normal_stroke() {
        assert_eq!(validate_stroke(&sample_stroke()), Ok(()));
    }

    #[test]
    fn live_room_whiteboard_accepts_short_and_alpha_hex_colors() {
        let mut short = sample_stroke();
        short.color = "#abc".to_string();
        assert_eq!(validate_stroke(&short), Ok(()));

        let mut alpha = sample_stroke();
        alpha.color = "#111827cc".to_string();
        assert_eq!(validate_stroke(&alpha), Ok(()));
    }

    #[test]
    fn live_room_whiteboard_rejects_invalid_stroke_fields() {
        let mut stroke = sample_stroke();
        stroke.id = " ".to_string();
        assert_eq!(
            validate_stroke(&stroke),
            Err("stroke id is invalid".to_string())
        );

        let mut stroke = sample_stroke();
        stroke.points = vec![WhiteboardPoint { x: 0.1, y: 0.2 }];
        assert_eq!(
            validate_stroke(&stroke),
            Err("stroke must contain at least two points".to_string())
        );

        let mut stroke = sample_stroke();
        stroke.color = "#zzzzzz".to_string();
        assert_eq!(
            validate_stroke(&stroke),
            Err("stroke color is invalid".to_string())
        );

        let mut stroke = sample_stroke();
        stroke.width = 0.5;
        assert_eq!(
            validate_stroke(&stroke),
            Err("stroke width is invalid".to_string())
        );

        let mut stroke = sample_stroke();
        stroke.points[0].x = 1.1;
        assert_eq!(
            validate_stroke(&stroke),
            Err("stroke point is outside the board".to_string())
        );
    }

    #[test]
    fn live_room_whiteboard_append_rejects_stroke_cap() {
        let mut state = WhiteboardState::default();
        for i in 0..MAX_STROKES {
            let mut stroke = sample_stroke();
            stroke.id = format!("stroke-{i}");
            append_stroke(&mut state, stroke).unwrap();
        }

        let err = append_stroke(&mut state, sample_stroke()).unwrap_err();
        assert_eq!(err, "clear the board before adding more strokes");
        assert_eq!(state.strokes.len(), MAX_STROKES);
        assert_eq!(state.strokes.first().unwrap().id, "stroke-0");
    }

    #[test]
    fn live_room_whiteboard_finish_active_stroke_adds_release_point() {
        let mut state = WhiteboardState {
            active_stroke: Some(WhiteboardStroke {
                id: "active".to_string(),
                points: vec![WhiteboardPoint { x: 0.1, y: 0.2 }],
                color: "#111827".to_string(),
                width: 4.0,
                tool: WhiteboardTool::Pen,
            }),
            ..WhiteboardState::default()
        };

        let emitted = finish_active_stroke(&mut state, WhiteboardPoint { x: 0.3, y: 0.4 })
            .expect("active stroke should finalize");

        assert_eq!(emitted.points.len(), 2);
        assert_eq!(state.strokes.len(), 1);
        assert!(state.active_stroke.is_none());
    }

    #[test]
    fn live_room_whiteboard_syncs_when_incoming_state_changes() {
        let mut local = WhiteboardState::default();
        let mut last_props = WhiteboardState::default();
        let incoming = WhiteboardState {
            strokes: vec![sample_stroke()],
            ..WhiteboardState::default()
        };

        sync_board_from_props(&mut local, &mut last_props, &incoming);

        assert_eq!(local, incoming);
        assert_eq!(last_props, incoming);
    }

    #[test]
    fn live_room_whiteboard_remove_stroke_drops_only_the_matching_id() {
        let mut state = WhiteboardState::default();
        let mut a = sample_stroke();
        a.id = "a".into();
        let mut b = sample_stroke();
        b.id = "b".into();
        append_stroke(&mut state, a).unwrap();
        append_stroke(&mut state, b).unwrap();

        remove_stroke(&mut state, "a");

        assert_eq!(state.strokes.len(), 1);
        assert_eq!(state.strokes[0].id, "b");
        // Removing an unknown id is a no-op, never a panic.
        remove_stroke(&mut state, "missing");
        assert_eq!(state.strokes.len(), 1);
    }

    #[test]
    fn live_room_whiteboard_snapshot_replaces_board_and_filters_invalid() {
        let mut state = WhiteboardState {
            strokes: vec![sample_stroke()],
            active_stroke: Some(sample_stroke()),
            ..WhiteboardState::default()
        };
        let mut good = sample_stroke();
        good.id = "good".into();
        let mut bad = sample_stroke();
        bad.id = "bad".into();
        bad.color = "#zzz".into();

        apply_snapshot(&mut state, vec![good, bad]);

        assert_eq!(state.strokes.len(), 1);
        assert_eq!(state.strokes[0].id, "good");
        assert!(state.active_stroke.is_none());
    }

    #[test]
    fn live_room_whiteboard_clear_resets_strokes_and_active_stroke() {
        let mut state = WhiteboardState {
            strokes: vec![sample_stroke()],
            active_stroke: Some(sample_stroke()),
            ..WhiteboardState::default()
        };

        clear_board(&mut state);

        assert!(state.strokes.is_empty());
        assert!(state.active_stroke.is_none());
    }
}

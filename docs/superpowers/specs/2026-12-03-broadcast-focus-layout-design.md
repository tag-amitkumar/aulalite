# Teacher broadcast: compact top + full-screen class mode

Approved by the owner in chat on 2026-12-03 ("yes, go ahead and build it").

## Why
While teaching, the whiteboard is what the teacher uses most. Today ~450px of
heading, health card, tabs, a badge row, a "WHITEBOARD" label and two toolbar
rows sit above the board, so the board is small.

## Goals
- Normal view, once live: no page heading; the stage tabs, LIVE/REC/quality
  badges, health dots, "Room diagnostics" and a new **Full screen** button share
  one row at the top of the stage; the board tools fit in one row; the board
  gets the rest of the height.
- **Full screen** button: hides the app menu and top bar and puts the browser
  in real full screen (Esc or the button exits). The top of the stage holds the
  status row and the class controls (mic, camera, background, share screen,
  End class); the camera is a small tile at the top right; chat stays at the
  side (still collapsible); the board fills the rest.

## Non-goals / anti-goals
- The student view is unchanged.
- The board keeps its exact 5:3 shape (strokes map one-to-one onto students'
  boards); "maximum" means the largest 5:3 box that fits.
- No change to media, WHIP, socket or whiteboard logic; the self-view video
  stays one DOM node (Invariant B) and is only repositioned with CSS.
- Pre-live (device check) page keeps its heading.

## Approach (owner picked)
Markup change in `live_room_broadcast.rs` + one appended CSS block in both
`components.css` copies. Full screen = a `focus` signal that adds
`live-room-broadcast--focus` (CSS hides the shell chrome with `:has`) plus
`document.documentElement.requestFullscreen()`; a `fullscreenchange` listener
clears focus when the browser leaves full screen (Esc). Fullscreening the whole
document (not the room element) keeps toasts/overlays visible. Where the
browser refuses full screen, focus mode still works inside the window.

Alternatives not taken: fullscreening only the room element (overlays outside
it vanish); a separate "class mode" route (duplicates the stateful room).

## Builder's calls
- Reactions bar and poll composer stay below the board in both modes.
- Health strip is rendered inside the stage top row only while live; before
  going live it stays where it is.
- Deploy is a separate step that needs the owner's go-ahead.

//! Curated re-exports of `dioxus-kinetics` components for AulaLite.
//!
//! The `kinetics::prelude` and AulaLite's own `design_system` top-level exports
//! share many names (`Button`, `Toast`, `Switch`, `Select`, `Sheet`, `Avatar`,
//! `Badge`, `EmptyState`, `Tabs`, `Tooltip`, `DropdownMenu`, `Checkbox`,
//! `Skeleton`, `Spinner`, …). To let a feature module freely write both
//! `use design_system::*;` and `use design_system::kinetics_ui::*;` without
//! ambiguous-import errors, this module re-exports **only** the kinetics
//! components AulaLite does NOT already provide — the genuine value-adds:
//! glass surfaces, metric cards, command palette, data tables, the motion /
//! Scene system, and the AI surfaces.
//!
//! For the colliding primitives, keep using AulaLite's `design_system`
//! versions; for everything below, prefer the kinetics version.

// ── Surfaces, layout & navigation value-adds ───────────────────────────────
pub use kinetics::prelude::{
    Accordion, AccordionSection, Alert, AlertTone, Breadcrumb, BreadcrumbItem, ContentPlane,
    GlassLayer, GlassSurface, Heading, IconButton, IconButtonSize, IconButtonTone, Pagination,
    Popover, PopoverSide, Progress, Sidebar, SidebarItem, SidebarSection, Slider, Stack, Stepper,
    StepperStep, Surface, Text, TextVariant, Toolbar,
};

// ── Selection / data controls value-adds ───────────────────────────────────
pub use kinetics::prelude::{
    Combobox, ComboboxOption, DataTable, DataTableColumn, DataTableRow, DatePicker, Dialog,
    DialogAction, DialogActionTone, MetricCard, MetricReadout, MetricTone, RadioGroup, RadioOption,
    SegmentItem, SegmentedControl, SortDirection,
};

// NOTE: kinetics' AI surfaces (AssistantPanel, StreamingText, CitationChip,
// AgentTimeline, PromptInput, SourceCard, …) are deliberately NOT re-exported.
// AulaLite stays AI-free; AI-assisted study is handled by the separate
// `elementors` system (https://github.com/ChiranjibChaudhuri/elementors), not
// embedded here. The components still compile inside the kinetics dependency;
// they're just not part of AulaLite's component surface.

// ── Command palette (Cmd-K) ────────────────────────────────────────────────
pub use kinetics::prelude::{CommandFinder, CommandGroup, CommandItem, CommandMenu};

// ── Motion / cinematic system ──────────────────────────────────────────────
pub use kinetics::prelude::{
    Clip, Cue, KineticBox, KineticText, MotionPath, Presence, PresenceCue, PresenceGate, Scene,
    SceneContext, Sequence, SequenceContext, SharedElement, SharedLayout, SplitMode, SplitText,
    TimelineScope,
};

// ── Cinematic blocks (ui-blocks) ───────────────────────────────────────────
pub use kinetics::prelude::{
    Caption, LowerThird, LowerThirdAccent, MetricCounter, SocialOverlay, SocialPlatform,
    WipeTransition,
};

// ── Glass material model + layout/token helpers ────────────────────────────
pub use kinetics::prelude::{
    resolve_glass, Density, GlassDensity, GlassLevel, GlassPolicy, GlassRecipe, GlassRequest,
    GlassTone, Theme, ThemeMode,
};

// ── Motion runtime hooks (Scene driving, reduced-motion) ───────────────────
pub use kinetics::prelude::{
    use_animation_value, use_reduced_motion, SceneClock, SceneDriver, SceneState,
};

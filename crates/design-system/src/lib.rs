// crates/design-system/src/lib.rs
//! Design system primitives. Real components added in Section F.

pub mod badge;
pub mod button;
pub mod card;
pub mod checkbox;
pub mod datetime_picker;
pub mod empty_state;
pub mod form_error;
pub mod input;
pub mod markdown_editor;
pub mod modal;
pub mod select;
pub mod spinner;
pub mod tabs;
pub mod toggle;
pub mod tokens;

pub use badge::{Badge, BadgeTone};
pub use button::{Button, ButtonProps, ButtonVariant};
pub use card::{Card, CardProps};
pub use checkbox::Checkbox;
pub use datetime_picker::DateTimePicker;
pub use empty_state::EmptyState;
pub use form_error::{FormError, FormErrorProps};
pub use input::{Input, InputProps};
pub use markdown_editor::MarkdownEditor;
pub use modal::Modal;
pub use select::{Select, SelectOption};
pub use spinner::Spinner;
pub use tabs::{Tab, Tabs};
pub use toggle::Toggle;

// crates/design-system/src/lib.rs
//! Design system primitives. Real components added in Section F.

pub mod badge;
pub mod button;
pub mod card;
pub mod checkbox;
pub mod form_error;
pub mod input;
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
pub use form_error::{FormError, FormErrorProps};
pub use input::{Input, InputProps};
pub use modal::Modal;
pub use select::{Select, SelectOption};
pub use spinner::Spinner;
pub use tabs::{Tab, Tabs};
pub use toggle::Toggle;

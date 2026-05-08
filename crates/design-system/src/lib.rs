// crates/design-system/src/lib.rs
//! Design system primitives. Real components added in Section F.

pub mod button;
pub mod card;
pub mod form_error;
pub mod input;
pub mod modal;
pub mod spinner;
pub mod tabs;
pub mod tokens;

pub use button::{Button, ButtonProps, ButtonVariant};
pub use card::{Card, CardProps};
pub use form_error::{FormError, FormErrorProps};
pub use input::{Input, InputProps};
pub use modal::Modal;
pub use spinner::Spinner;
pub use tabs::{Tab, Tabs};

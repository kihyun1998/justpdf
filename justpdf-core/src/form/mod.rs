pub mod appearance;
pub(crate) mod detach;
pub mod fill;
pub mod flatten;
pub mod parse;
pub mod types;
pub(crate) mod xfa;

pub use fill::{get_field_value, set_field_value, toggle_checkbox};
pub use flatten::flatten_form;
pub use parse::{has_form_fields, parse_acroform};
pub use types::*;

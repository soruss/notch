//! Pieces shared by the Notch Island app and its hook helper. Nothing in here
//! touches the screen, so all of it runs under `cargo test`.

pub mod json;
pub mod paths;
pub mod process;
pub mod projects;
pub mod store;

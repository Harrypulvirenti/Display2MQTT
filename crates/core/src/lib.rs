#![forbid(unsafe_code)]

#[cfg(all(windows, feature = "sim", not(debug_assertions)))]
compile_error!("sim must be disabled for Windows release builds");

mod config;
mod domain;
mod refresh;
pub use config::*;
pub use domain::*;
pub use refresh::*;
mod planner;
pub use planner::*;
mod backend;
pub use backend::*;
mod journal;
#[cfg(feature = "sim")]
pub mod sim;
pub use journal::*;
mod transition;
pub use transition::*;

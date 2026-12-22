pub mod accounts;
pub mod config;
pub mod error;
pub mod instances;
pub mod java;
pub mod loaders;
pub mod minecraft;
pub mod paths;
pub mod providers;
pub mod reviews;
pub mod updater;

pub use error::{LauncherError, Result};
pub use paths::LauncherPaths;

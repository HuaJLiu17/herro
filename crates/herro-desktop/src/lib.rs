//! Native application adapters. `windows` names the platform services the
//! coordinator calls; on a Mac the same interface comes from `macos/`.

pub mod accuracy;
#[cfg(not(target_os = "macos"))]
pub mod asr;
#[cfg(target_os = "macos")]
#[path = "macos/asr.rs"]
pub mod asr;
pub mod audio;
pub mod coordinator;
pub mod delivery;
pub mod diagnostics;
pub mod ipc;
pub mod settings;
pub mod store;
pub mod supervisor;
#[cfg(not(target_os = "macos"))]
pub mod windows;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
pub mod windows;

/// Where Herro keeps settings and history when no `--profile` is given.
pub fn default_profile() -> Option<std::path::PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|home| std::path::Path::new(&home).join("Library/Application Support/Herro"))
    } else {
        std::env::var_os("APPDATA").map(|data| std::path::Path::new(&data).join("Herro"))
    }
}

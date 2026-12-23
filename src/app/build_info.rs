//! What this build is, as stamped by the release workflow: shown on
//! 设置 › 关于 and in the macOS about panel.

use gpui_kit::SharedString;

use crate::i18n::t;

/// This build's version, from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The commit the release was built from.
pub const COMMIT: Option<&str> = option_env!("SHELLRS_COMMIT");

/// The day the release was built, `YYYY-MM-DD`.
pub const BUILD_DATE: Option<&str> = option_env!("SHELLRS_BUILD_DATE");

/// The ShellRS website.
pub const WEBSITE: &str = "https://shellrs.com";

/// The platform as 设置 › 关于 names it in the version's tooltip: the
/// system and architecture, and for a portable copy that it is one.
pub fn platform_label(portable: bool) -> SharedString {
    match (std::env::consts::OS, std::env::consts::ARCH, portable) {
        ("macos", "aarch64", _) => "macOS · Apple Silicon".into(),
        ("macos", "x86_64", _) => "macOS · Intel".into(),
        ("windows", "x86_64", true) => t!("settings.about.platform.windows_portable"),
        ("windows", "x86_64", false) => "Windows · x64".into(),
        ("linux", "x86_64", true) => t!("settings.about.platform.linux_x64_portable"),
        ("linux", "x86_64", false) => "Linux · x64".into(),
        ("linux", "aarch64", true) => t!("settings.about.platform.linux_arm64_portable"),
        ("linux", "aarch64", false) => "Linux · ARM64".into(),
        (os, _, _) => os.into(),
    }
}

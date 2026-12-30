//! Notification message templates with multi-language support.
//!
//! Language is selected via the `TRADE_APP_LANG` environment variable.
//! Supported: `en` (default), `ja`, `zh`, `ru`, `vi`.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Ja,
    Zh,
    Ru,
    Vi,
}

impl Lang {
    fn parse(raw: &str) -> Self {
        let s = raw.trim().to_ascii_lowercase();
        let code = s.split(['_', '-', '.']).next().unwrap_or("");
        match code {
            "ja" | "jp" | "jpn" => Lang::Ja,
            "zh" | "cn" | "chi" | "zho" => Lang::Zh,
            "ru" | "rus" => Lang::Ru,
            "vi" | "vn" | "vie" => Lang::Vi,
            _ => Lang::En,
        }
    }
}

static LANG: OnceLock<Lang> = OnceLock::new();

/// Initialize the global language from the `TRADE_APP_LANG` env var.
/// Safe to call multiple times — only the first call takes effect.
pub fn init_from_env() {
    let lang = std::env::var("TRADE_APP_LANG")
        .map(|v| Lang::parse(&v))
        .unwrap_or(Lang::En);
    let _ = LANG.set(lang);
    log::info!("Notification language: {:?}", lang);
}

pub fn lang() -> Lang {
    *LANG.get().unwrap_or(&Lang::En)
}

// ─── Templates ───────────────────────────────────────────────────────────────


mod entry;
mod lifecycle;
mod alerts;
mod status;

pub use entry::*;
pub use lifecycle::*;
pub use alerts::*;
pub use status::*;

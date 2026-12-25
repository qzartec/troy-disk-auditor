use std::sync::Arc;

use troy_model::ThemePalette;

use crate::strings::{DefaultEnglishStrings, TroyStrings};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostSourceInfo {
    pub protocol: String,
    pub display_label: String,
    pub masked_label: Option<String>,
    pub can_navigate_parent: bool,
    pub can_navigate_root: bool,
}

impl HostSourceInfo {
    #[must_use]
    pub fn is_remote(&self) -> bool {
        let p = self.protocol.trim();
        !p.is_empty() && !p.eq_ignore_ascii_case("LOCAL")
    }

    #[must_use]
    pub fn effective_label(&self, streamer_mode: bool, hidden_token: &str) -> String {
        if streamer_mode {
            if let Some(ref masked) = self.masked_label {
                return masked.clone();
            }
            if self.protocol.is_empty() {
                return hidden_token.to_string();
            }
            return format!("{} · {hidden_token}", self.protocol);
        }
        if self.protocol.is_empty() {
            self.display_label.clone()
        } else if self.display_label.is_empty() {
            self.protocol.clone()
        } else {
            format!("{} · {}", self.protocol, self.display_label)
        }
    }
}

#[must_use]
pub fn mask_path_for_streamer(raw: &str, hidden_token: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    let trimmed = raw.trim_end_matches(['/', '\\']);
    let leaf = trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    if leaf.is_empty() || leaf == trimmed {
        hidden_token.to_string()
    } else {
        format!("{hidden_token}/{leaf}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDestinationProfile {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub default_path: String,
    pub requires_password_prompt: bool,
    pub blocked_by_policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDirEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBrowseOutcome {
    Loading,
    Entries(Vec<RemoteDirEntry>),
    AuthRequired(String),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDestinationSelection {
    pub profile_id: String,
    pub profile_name: String,
    pub protocol: String,
    pub remote_path: String,
    pub inline_secret: Option<String>,
}

pub trait DestinationPickerProvider: Send + Sync {
    fn list_profiles(&self) -> Vec<SavedDestinationProfile>;

    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> RemoteBrowseOutcome;

    fn probe_free_space(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String>;
}

pub struct TroyUiHostConfig {
    pub embedded_mode: bool,
    pub streamer_mode: bool,
    pub source_info: Option<HostSourceInfo>,
    pub strings: Arc<dyn TroyStrings>,
    pub theme_override: Option<ThemePalette>,
    pub destination_picker: Option<Box<dyn DestinationPickerProvider>>,
}

impl Default for TroyUiHostConfig {
    fn default() -> Self {
        Self {
            embedded_mode: false,
            streamer_mode: false,
            source_info: None,
            strings: Arc::new(DefaultEnglishStrings),
            theme_override: None,
            destination_picker: None,
        }
    }
}



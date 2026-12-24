//! Host embedding configuration (`TroyUiHostConfig`) and remote destination picker
//! contracts (`DestinationPickerProvider`) for embedding `troy-ui` inside external host applications.

use std::sync::Arc;

use troy_model::ThemePalette;

use crate::strings::{DefaultEnglishStrings, TroyStrings};

/// Describes the active remote or local source shown in the embedded toolbar badge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostSourceInfo {
    /// Short protocol tag, e.g. `"LOCAL"`, `"SSH"`, `"SFTP"`, `"FTP"`, `"S3"`, `"SMB"`.
    pub protocol: String,
    /// Human-readable source label (e.g. `"prod-01:/var/log"` or `"s3://backups"`).
    pub display_label: String,
    /// Optional masked label shown when Streamer Mode is enabled.
    pub masked_label: Option<String>,
    /// Whether the host can scan the parent directory of the current root ("Up").
    pub can_navigate_parent: bool,
    /// Whether the host can jump to the protocol/volume/bucket/share root ("Root").
    pub can_navigate_root: bool,
}

impl HostSourceInfo {
    /// Returns `true` when this source describes a remote endpoint (`SSH`, `SFTP`, `FTP`,
    /// `S3`, `SMB`) rather than the local filesystem (`""` or `"LOCAL"`).
    #[must_use]
    pub fn is_remote(&self) -> bool {
        let p = self.protocol.trim();
        !p.is_empty() && !p.eq_ignore_ascii_case("LOCAL")
    }

    /// Returns the display string honoring `streamer_mode` label masking.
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

/// Masks hostnames, bucket names, and sensitive paths when Streamer Mode is enabled.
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

/// Saved remote connection offered by the host inside the Backup dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDestinationProfile {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub default_path: String,
    pub requires_password_prompt: bool,
    /// When `Some(reason)`, Enterprise Policy disallows selecting this connection.
    pub blocked_by_policy: Option<String>,
}

/// Single entry returned by [`DestinationPickerProvider::browse_subfolders`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDirEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
}

/// Outcome of browsing remote subfolders on a saved connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBrowseOutcome {
    /// Background network listing is still in progress; UI should stay non-blocking and poll again.
    Loading,
    Entries(Vec<RemoteDirEntry>),
    AuthRequired(String),
    Error(String),
}

/// Confirmed remote destination chosen via [`DestinationPickerProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDestinationSelection {
    pub profile_id: String,
    pub profile_name: String,
    pub protocol: String,
    pub remote_path: String,
    /// Ephemeral password/passphrase entered inline (cleared immediately from UI state).
    pub inline_secret: Option<String>,
}

/// Pluggable host provider supplying saved connections, remote subfolder browsing,
/// and remote free-space probing inside the Backup dialog.
pub trait DestinationPickerProvider: Send + Sync {
    /// Lists saved host connections (SSH/SFTP, FTP/FTPS, S3, SMB).
    fn list_profiles(&self) -> Vec<SavedDestinationProfile>;

    /// Lists subfolders under `path` on `profile_id`, optionally using an ephemeral inline secret.
    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> RemoteBrowseOutcome;

    /// Probes available free bytes at `path` on `profile_id` (`Ok(None)` if protocol doesn't report it).
    fn probe_free_space(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String>;
}

/// Host embedding configuration controlling standalone vs. embedded host mode,
/// localization (`TroyStrings`), optional theme override, Streamer Mode masking,
/// and remote destination selection.
pub struct TroyUiHostConfig {
    /// When `true`, hides Overview and shows the source badge, "Up / Root" navigation,
    /// and "Stop & Show Collected" on the scanning screen.
    pub embedded_mode: bool,
    /// Masks hostnames, connection names, and sensitive path prefixes during screen sharing.
    pub streamer_mode: bool,
    /// Active source badge and host-level navigation flags in embedded mode.
    pub source_info: Option<HostSourceInfo>,
    /// Localization provider (defaults to [`DefaultEnglishStrings`]).
    pub strings: Arc<dyn TroyStrings>,
    /// Optional theme palette override (e.g. a custom host dark chrome) while preserving
    /// Troy's OKLCH sunburst category colors.
    pub theme_override: Option<ThemePalette>,
    /// Optional host saved-connection destination picker for the Backup dialog.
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



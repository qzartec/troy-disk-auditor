//! Byte unit conventions (SI base 1000 default, IEC base 1024 optional)
//! and deterministic tabular-number formatting helpers.

use serde::{Deserialize, Serialize};

/// Byte-size unit convention.
///
/// Defaults to `SizeUnit::Si` (base 1000).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SizeUnit {
    /// Decimal units (base 1000): B, KB, MB, GB, TB, PB.
    #[default]
    Si,
    /// Binary units (base 1024): B, KiB, MiB, GiB, TiB, PiB.
    Iec,
}

impl SizeUnit {
    const SI_SUFFIXES: &'static [&'static str] = &["B", "KB", "MB", "GB", "TB", "PB"];
    const IEC_SUFFIXES: &'static [&'static str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

    /// Numeric base for this unit system (`1000.0` or `1024.0`).
    #[must_use]
    pub const fn base(self) -> f64 {
        match self {
            Self::Si => 1000.0,
            Self::Iec => 1024.0,
        }
    }

    /// Suffix table ordered from bytes through petabytes/pebibytes.
    #[must_use]
    pub const fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Si => Self::SI_SUFFIXES,
            Self::Iec => Self::IEC_SUFFIXES,
        }
    }
}

/// Formats a byte count using the given unit convention (`SI` or `IEC`).
///
/// - Bytes below the base are rendered as integers (e.g., `"0 B"`, `"512 B"`).
/// - Scaled values `< 10` render with 2 decimal places (`"1.50 GB"`).
/// - Scaled values in `[10, 100)` render with 1 decimal place (`"42.3 MB"`).
/// - Scaled values `>= 100` render as whole numbers or 1 decimal place (`"512 GB"`).
#[must_use]
pub fn format_size(bytes: u64, unit: SizeUnit) -> String {
    let base = unit.base();
    let suffixes = unit.suffixes();

    if (bytes as f64) < base {
        return format!("{bytes} {}", suffixes[0]);
    }

    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= base && idx < suffixes.len() - 1 {
        value /= base;
        idx += 1;
    }

    if value < 10.0 {
        format!("{value:.2} {}", suffixes[idx])
    } else if value < 100.0 {
        format!("{value:.1} {}", suffixes[idx])
    } else {
        format!("{value:.0} {}", suffixes[idx])
    }
}

/// Formats `part / total` as a human-readable percentage string.
///
/// Edge cases:
/// - `total == 0` or `part == 0` returns `"0.0%"`.
/// - Very small positive ratios (`< 0.1%`) return `"<0.1%"`.
/// - Otherwise returns one decimal place clamped to `100.0%` (e.g., `"42.5%"`).
#[must_use]
pub fn format_percent(part: u64, total: u64) -> String {
    if total == 0 || part == 0 {
        return "0.0%".to_string();
    }
    let pct = (part as f64 / total as f64) * 100.0;
    if pct < 0.1 {
        "<0.1%".to_string()
    } else if pct >= 100.0 {
        "100.0%".to_string()
    } else {
        format!("{pct:.1}%")
    }
}

/// Formats a non-negative integer count with comma thousands separators
/// (e.g., `0` -> `"0"`, `12_500` -> `"12,500"`, `1_234_567` -> `"1,234,567"`).
#[must_use]
pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a scan throughput rate in files per second.
#[must_use]
pub fn format_rate_files_per_sec(rate: f64) -> String {
    if !rate.is_finite() || rate <= 0.0 {
        return "0 files/s".to_string();
    }
    if rate >= 1_000_000.0 {
        format!("{:.2}M files/s", rate / 1_000_000.0)
    } else if rate >= 1_000.0 {
        format!("{:.1}k files/s", rate / 1_000.0)
    } else {
        format!("{rate:.0} files/s")
    }
}



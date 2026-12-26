use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SizeUnit {
    #[default]
    Si,
    Iec,
}

impl SizeUnit {
    const SI_SUFFIXES: &'static [&'static str] = &["B", "KB", "MB", "GB", "TB", "PB"];
    const IEC_SUFFIXES: &'static [&'static str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

    #[must_use]
    pub const fn base(self) -> f64 {
        match self {
            Self::Si => 1000.0,
            Self::Iec => 1024.0,
        }
    }

    #[must_use]
    pub const fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Si => Self::SI_SUFFIXES,
            Self::Iec => Self::IEC_SUFFIXES,
        }
    }
}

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
        let rounded = (value * 100.0).round() / 100.0;
        if rounded < 10.0 {
            return format!("{rounded:.2} {}", suffixes[idx]);
        }
        value = rounded;
    }

    if value < 100.0 {
        let rounded = (value * 10.0).round() / 10.0;
        if rounded < 100.0 {
            return format!("{rounded:.1} {}", suffixes[idx]);
        }
        value = rounded;
    }

    let rounded = value.round();
    if rounded >= base && idx < suffixes.len() - 1 {
        idx += 1;
        let promoted = rounded / base;
        return format!("{promoted:.2} {}", suffixes[idx]);
    }
    format!("{rounded:.0} {}", suffixes[idx])
}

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



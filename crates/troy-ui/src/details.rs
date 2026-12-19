//! File details below the disk map. Only query the entry under inspection.
//! A slow filesystem must never stall pointer motion or supply dates for another entry.
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc,
    time::SystemTime,
};

use chrono::{DateTime, Local};
use egui::{pos2, vec2, Align2, Context, FontId, Rect, Sense, Stroke, StrokeKind, Ui};
use troy_model::{format_size, NodeId, SourceKind, ThemePalette};
use troy_state::AppState;

use crate::theme::{scale_alpha, staged_color, to_color32};
use crate::widgets::{icon, line, title, Icon};

#[derive(Clone, Debug)]
struct Dates {
    modified: String,
    accessed: String,
}

impl Dates {
    fn read(path: &Path) -> Self {
        let meta = std::fs::symlink_metadata(path).ok();
        let format = |time: Option<SystemTime>| {
            time.map(|t| {
                DateTime::<Local>::from(t)
                    .format("%d.%m.%Y  %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "Unavailable".to_owned())
        };
        Self {
            modified: format(meta.as_ref().and_then(|m| m.modified().ok())),
            accessed: format(meta.as_ref().and_then(|m| m.accessed().ok())),
        }
    }
}

type Key = (u64, NodeId);

struct Lookup {
    request: mpsc::Sender<(Key, PathBuf)>,
    result: mpsc::Receiver<(Key, Dates)>,
}

impl Lookup {
    fn start(ctx: Context) -> Self {
        let (request, rx) = mpsc::channel::<(Key, PathBuf)>();
        let (tx, result) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                // Coalesce pending requests while moving across many narrow sectors.
                let (key, path) = rx.try_iter().last().unwrap_or(first);
                if tx.send((key, Dates::read(&path))).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { request, result }
    }
}

#[derive(Default)]
pub(crate) struct Details {
    worker: Option<Lookup>,
    pending: Option<Key>,
    cache: VecDeque<(Key, Dates)>,
}

impl Details {
    fn dates(&mut self, ctx: &Context, key: Key, path: &Path) -> Option<&Dates> {
        let worker = self
            .worker
            .get_or_insert_with(|| Lookup::start(ctx.clone()));
        for (id, dates) in worker.result.try_iter() {
            if self.pending == Some(id) {
                self.pending = None;
            }
            self.cache.push_front((id, dates));
            self.cache.truncate(64);
        }
        if let Some((_, d)) = self.cache.iter().find(|(id, _)| *id == key) {
            return Some(d);
        }
        if self.pending != Some(key) && worker.request.send((key, path.to_owned())).is_ok() {
            self.pending = Some(key);
        }
        None
    }

    pub fn paint(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        state: &AppState,
        pal: &ThemePalette,
        policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    ) {
        let id = state.inspected_node();
        let Some(tree) = state.tree.as_ref() else {
            return;
        };
        let Some(n) = tree.node(id) else { return };
        let path = tree.full_path(id);
        let unavailable = n.flags.is_hidden_space() || tree.source_kind == SourceKind::CloudRemote;
        let dates = if unavailable {
            None
        } else {
            self.dates(ui.ctx(), (state.tree_revision, id), &path)
        };
        let pending = if unavailable { "Unavailable" } else { "…" };
        let p = ui.painter_at(rect);
        let foreground = to_color32(pal.text_primary);
        let muted = to_color32(pal.text_secondary);
        let staged = state.collector.covering_node(tree, id);
        let highlight = if staged.is_some() {
            staged_color(pal)
        } else {
            to_color32(pal.accent_primary)
        };
        let (status, warning) = if staged.is_some() {
            (
                if staged == Some(id) {
                    "Marked for deletion"
                } else {
                    "Included with parent"
                },
                true,
            )
        } else if n.flags.is_protected()
            || (!unavailable && policy.is_some_and(|policy| policy.check(&path).is_err()))
        {
            ("Protected", true)
        } else if n.flags.is_restricted() {
            ("Limited access", true)
        } else if n.flags.is_hidden_space() {
            ("Virtual space", false)
        } else if n.flags.is_symlink() || n.flags.is_reparse() {
            ("Link", true)
        } else if n.flags.is_hardlink_primary() || n.flags.is_hardlink_secondary() {
            ("Hard link", true)
        } else if n.flags.is_cloud_only() {
            ("Cloud only", true)
        } else if n.flags.is_dir() {
            ("Folder", false)
        } else {
            (
                troy_model::FileCategory::from_name(tree.name(id)).label(),
                false,
            )
        };
        let surface = to_color32(pal.surface);
        let edge = if staged.is_some() {
            scale_alpha(highlight, 0.52)
        } else {
            to_color32(pal.specular_rim)
        };
        let bg = if staged.is_some() {
            surface.lerp_to_gamma(highlight, 0.12)
        } else {
            surface
        };
        p.rect(rect, 12, bg, Stroke::new(1., edge), StrokeKind::Inside);
        let x = rect.left() + 16.;
        let y = rect.top() + 19.;
        let right = rect.right() - 16.;
        icon(
            &p,
            pos2(x + 8., y),
            if n.flags.is_dir() {
                Icon::Folder
            } else {
                Icon::File
            },
            highlight,
        );
        let status_rect = p.text(
            pos2(right, y),
            Align2::RIGHT_CENTER,
            status,
            title(ui, 13.),
            if warning { staged_color(pal) } else { muted },
        );
        line(
            &p,
            pos2(x + 26., y),
            status_rect.left() - x - 36.,
            tree.name(id),
            title(ui, 17.),
            foreground,
        );
        let location = if n.flags.is_hidden_space() {
            "Unaccounted space on this volume".into()
        } else {
            path.to_string_lossy()
        };
        line(
            &p,
            pos2(x, y + 21.),
            right - x,
            &location,
            FontId::proportional(13.),
            muted,
        );
        ui.interact(
            Rect::from_min_max(rect.min, pos2(rect.right(), y + 30.)),
            ui.make_persistent_id("details_path"),
            Sense::hover(),
        )
        .on_hover_text(location);

        let size = format_size(n.allocated_bytes, state.size_unit);
        let contents = if n.flags.is_dir() {
            format!("{} files · {} folders", n.file_count, n.dir_count)
        } else {
            format_size(n.logical_bytes, state.size_unit)
        };
        let fields = [
            ("On disk", size.as_str()),
            (
                if n.flags.is_dir() {
                    "Contents"
                } else {
                    "File size"
                },
                contents.as_str(),
            ),
            ("Modified", dates.map_or(pending, |d| d.modified.as_str())),
            (
                "Last accessed",
                dates.map_or(pending, |d| d.accessed.as_str()),
            ),
        ];
        let narrow = rect.width() < 635.;
        let cols = if narrow { 2 } else { 4 };
        let step = (right - x) / cols as f32;
        for (i, (label, value)) in fields.into_iter().enumerate() {
            let left = x + step * (i % cols) as f32;
            let top = y + 48. + (i / cols) as f32 * 40.;
            let label_size = FontId::proportional(12.);
            let w = if i % cols == cols - 1 {
                step
            } else {
                step - 6.
            };
            line(&p, pos2(left, top), w, label, label_size, muted);
            line(
                &p,
                pos2(left, top + 18.),
                w,
                value,
                title(ui, 13.),
                foreground,
            );
            let field = Rect::from_min_size(pos2(left, top - 8.), vec2(w, 36.));
            let help = match i {
                0 => "Allocated space. Shared data and hard links can reduce the space freed.",
                1 => "Counts include scanned subfolders. Inaccessible items may be missing.",
                2 => "Local time. A folder timestamp describes the folder itself.",
                _ => {
                    "Filesystem timestamp. Scans and apps can update it. Tracking may be disabled."
                }
            };
            ui.interact(field, ui.make_persistent_id(("detail", i)), Sense::hover())
                .on_hover_text(format!(
                    "{label}  ·  {value}\n{}",
                    if i == 1 && !n.flags.is_dir() {
                        "Logical file size before disk allocation."
                    } else {
                        help
                    }
                ));
        }
    }
}



use crate::strings::TroyStrings;
use crate::theme::{scale_alpha, to_color32};
use crate::widgets::{icon, title, Icon};
use egui::{vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Ui};
use troy_model::{format_size, FileCategory, Rgba8, SizeUnit, ThemePalette};
use troy_sunburst::{SectorKind, SunburstSector};

struct Symbol {
    glyph: Icon,
    ink: Color32,
    angle: f32,
    radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LegendGroup {
    Folders,
    Files,
    Type(FileCategory),
}

pub(crate) const ALL_FILE_CATEGORIES: [FileCategory; 8] = [
    FileCategory::Video,
    FileCategory::Image,
    FileCategory::Audio,
    FileCategory::Archive,
    FileCategory::Document,
    FileCategory::Code,
    FileCategory::Application,
    FileCategory::Other,
];

#[must_use]
pub(crate) const fn file_category_index(category: FileCategory) -> usize {
    match category {
        FileCategory::Video => 0,
        FileCategory::Image => 1,
        FileCategory::Audio => 2,
        FileCategory::Archive => 3,
        FileCategory::Document => 4,
        FileCategory::Code => 5,
        FileCategory::Application => 6,
        FileCategory::Other => 7,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CategoryTotals {
    pub bytes: [u64; 8],
    pub counts: [u64; 8],
    pub folders: u64,
    pub folder_bytes: u64,
}

impl CategoryTotals {
    pub fn add_file(&mut self, category: FileCategory, bytes: u64, count: u64) {
        let i = file_category_index(category);
        self.bytes[i] = self.bytes[i].saturating_add(bytes);
        self.counts[i] = self.counts[i].saturating_add(count);
    }

    pub fn summary(&self, group: LegendGroup) -> (u64, u64) {
        match group {
            LegendGroup::Folders => (self.folder_bytes, self.folders),
            LegendGroup::Files => (
                self.bytes.into_iter().fold(0, u64::saturating_add),
                self.counts.into_iter().fold(0, u64::saturating_add),
            ),
            LegendGroup::Type(cat) => {
                let i = file_category_index(cat);
                (self.bytes[i], self.counts[i])
            }
        }
    }
}

pub(crate) fn file_tint(pal: &ThemePalette, category: FileCategory) -> Rgba8 {
    if pal.is_dark {
        const COLORS: [u32; 8] = [
            0xff797e, 0x61d498, 0xae9aff, 0xf7c155, 0x71b7ff, 0x2bd5d0, 0xe68ec9, 0xa1aaba,
        ];
        Rgba8::from_hex(COLORS[file_category_index(category)])
    } else {
        pal.map_file_color(category, 0, 0).to_srgba8()
    }
}

pub(crate) fn folder_tint(dark: bool, ring: u8) -> Rgba8 {
    let step = ring.min(5);
    if dark {
        let tones = [0x304862, 0x425e79, 0x526c86, 0x607b92, 0x738ca5, 0x829bb4];
        Rgba8::from_hex(tones[usize::from(step)])
    } else {
        Rgba8::rgb(145 + 12 * step, 170 + 10 * step, 195 + 8 * step)
    }
}

#[must_use]
pub(crate) fn canonical_legend_palette(pal: &ThemePalette) -> ThemePalette {
    if pal.canvas.relative_luminance() < 0.35 {
        ThemePalette::obsidian_dark()
    } else {
        ThemePalette::daylight_light()
    }
}

pub(crate) fn vertical_legend_width(ui: &Ui, strings: &dyn TroyStrings) -> f32 {
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), FontId::proportional(13.), Color32::WHITE)
            .size()
            .x
    };
    let widest = ALL_FILE_CATEGORIES
        .into_iter()
        .map(|c| width(&strings.legend_category_label(c)))
        .fold(0.0, f32::max);
    (widest + width("999.9 GiB") + 52.).clamp(208., 260.)
}

pub(crate) struct LegendLayout {
    bounds: Rect,
    compact: bool,
    header: f32,
    row: f32,
    footer: f32,
}

impl LegendLayout {
    pub fn new(area: Rect, compact: bool) -> Self {
        let compact = compact || area.height() < 224.;
        let height = area.height().min(if compact { 28. } else { 436. }).max(0.);
        let width = area.width().max(0.);
        let offset = if compact {
            0.
        } else {
            (area.height() - height).max(0.) * 0.5
        };
        let bounds = Rect::from_min_size(area.min + vec2(0., offset), vec2(width, height));
        let header = if compact {
            0.
        } else {
            (height * 0.24).min(84.).min((height - 184.).max(42.))
        };
        let footer = if compact {
            height
        } else {
            (height * 0.13)
                .min(44.)
                .min((height - header - 160.).max(22.))
        };
        Self {
            bounds,
            compact,
            header,
            footer,
            row: (height - header - footer) / 8.,
        }
    }

    pub(crate) fn bounds(&self) -> Rect {
        self.bounds
    }

    fn hit(&self, group: LegendGroup) -> Rect {
        let b = self.bounds;
        if self.compact {
            let index = match group {
                LegendGroup::Folders => 0,
                LegendGroup::Files => 1,
                LegendGroup::Type(cat) => 2 + file_category_index(cat),
            };
            let w = b.width() / 10.;
            return Rect::from_min_size(b.min + vec2(index as f32 * w, 0.), vec2(w, b.height()));
        }
        match group {
            LegendGroup::Type(cat) => Rect::from_min_size(
                b.min + vec2(4., self.header + self.row * file_category_index(cat) as f32),
                vec2((b.width() - 8.).max(0.), self.row),
            ),
            LegendGroup::Folders | LegendGroup::Files => {
                let x = if group == LegendGroup::Folders {
                    b.left()
                } else {
                    b.center().x
                };
                Rect::from_min_size(
                    egui::pos2(x, b.bottom() - self.footer),
                    vec2(b.width() * 0.5, self.footer),
                )
            }
        }
    }
}

fn layout_clamped_galley(
    p: &Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let full = p.layout_no_wrap(text.to_owned(), font.clone(), color);
    if max_width <= 0.0 || full.size().x <= max_width {
        return full;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = String::from("…");
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let w = p
            .layout_no_wrap(candidate.clone(), font.clone(), color)
            .size()
            .x;
        if w <= max_width {
            best = candidate;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    p.layout_no_wrap(best, font, color)
}

fn paint_clamped_text(
    p: &Painter,
    pos: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> f32 {
    let galley = layout_clamped_galley(p, text, font, color, max_width);
    let drawn_w = galley.size().x;
    let rect = Align2::LEFT_CENTER.anchor_size(pos, galley.size());
    p.galley(rect.min, galley, color);
    drawn_w
}

#[derive(Default)]
pub struct MapKey {
    symbols: Vec<Symbol>,
    pinned: Option<LegendGroup>,
    dismissed: Option<LegendGroup>,
    active_group: Option<LegendGroup>,
    pointer_over_legend: bool,
}

impl MapKey {
    pub fn clear(&mut self) {
        self.symbols.clear();
        self.pointer_over_legend = false;
        self.active_group = None;
    }

    pub(crate) fn release_pointer(&mut self) {
        self.pointer_over_legend = false;
        self.active_group = None;
    }

    pub(crate) fn active_group(&self) -> Option<LegendGroup> {
        self.active_group
    }

    pub(crate) fn pinned_group(&self) -> Option<LegendGroup> {
        self.pinned
    }

    pub(crate) fn clear_pinned(&mut self) {
        self.pinned = None;
        self.dismissed = None;
        self.active_group = None;
    }

    pub(crate) fn pointer_over_legend(&self) -> bool {
        self.pointer_over_legend
    }

    pub fn record(&mut self, sector: &SunburstSector) {
        let radius = sector.mid_radius();
        if sector.outer_radius - sector.inner_radius < 28. || radius * sector.angular_span() < 37. {
            return;
        }
        let glyph = match sector.kind {
            _ if sector.flags.is_restricted() => Icon::Lock,
            SectorKind::Folder | SectorKind::File => return,
            SectorKind::SmallerObjects { .. } => Icon::More,
            SectorKind::HiddenSpace => Icon::Lock,
        };
        let ink = if sector.outer_color.relative_luminance() > 0.16 {
            Color32::from_rgb(7, 23, 46)
        } else {
            Color32::WHITE
        };
        self.symbols.push(Symbol {
            glyph,
            ink,
            angle: sector.mid_angle(),
            radius,
        });
    }

    pub(crate) fn paint_symbols(&self, p: &Painter, center: Pos2) {
        for marker in &self.symbols {
            let at = center + egui::Vec2::angled(marker.angle) * marker.radius;
            icon(p, at, marker.glyph, scale_alpha(marker.ink, 0.92));
        }
    }

    pub fn is_highlighting(&self) -> bool {
        self.active_group.is_some()
    }

    fn groups() -> impl Iterator<Item = LegendGroup> {
        [LegendGroup::Folders, LegendGroup::Files]
            .into_iter()
            .chain(ALL_FILE_CATEGORIES.into_iter().map(LegendGroup::Type))
    }

    pub(crate) fn interact(
        &mut self,
        ui: &Ui,
        layout: &LegendLayout,
        root: &CategoryTotals,
        strings: &dyn TroyStrings,
    ) {
        self.pointer_over_legend = ui.rect_contains_pointer(layout.bounds);
        let mut hovered = None;
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        for group in Self::groups() {
            if matches!(group, LegendGroup::Type(_)) && root.summary(group).1 == 0 {
                if self.pinned == Some(group) {
                    self.pinned = None;
                }
                continue;
            }
            let response = ui.interact(
                layout.hit(group),
                ui.make_persistent_id(("map-legend-hit", group)),
                egui::Sense::click(),
            );
            if response.hovered() {
                self.pointer_over_legend = true;
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                hovered = Some(group);
            }
            if response.clicked() {
                self.pointer_over_legend = true;
                self.pinned = (self.pinned != Some(group)).then_some(group);
                self.dismissed = self.pinned.is_none().then_some(group);
            }
            if response.hovered() && (layout.compact || layout.bounds.width() < 204.) {
                let label = match group {
                    LegendGroup::Folders => strings.legend_folders(),
                    LegendGroup::Files => strings.legend_files(),
                    LegendGroup::Type(c) => strings.legend_category_label(c),
                };
                response.on_hover_text(label.as_ref());
            }
        }
        if escape {
            self.pinned = None;
            self.dismissed = hovered;
        }
        if self.dismissed != hovered {
            self.dismissed = None;
        }
        self.active_group = hovered
            .filter(|g| Some(*g) != self.dismissed)
            .or(self.pinned);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_legend(
        &self,
        ui: &Ui,
        painter: &Painter,
        layout: &LegendLayout,
        palette: &ThemePalette,
        totals: &CategoryTotals,
        scope: &str,
        unit: SizeUnit,
        strings: &dyn TroyStrings,
    ) {
        let b = layout.bounds;
        if b.width() < 12. || b.height() < 10. {
            return;
        }
        let p = &painter.with_clip_rect(b.intersect(painter.clip_rect()));
        let pal = canonical_legend_palette(palette);
        let fg = to_color32(pal.text_primary);
        let accent = to_color32(pal.accent_primary);
        let color = |cat| to_color32(file_tint(&pal, cat));
        let small = layout.row < 23. || b.width() < 170.;
        let font = FontId::proportional(if small { 11. } else { 13. });
        p.rect_filled(b, 10, to_color32(pal.surface));
        p.rect_stroke(
            b,
            10,
            egui::Stroke::new(1., to_color32(pal.specular_rim)),
            egui::StrokeKind::Inside,
        );
        let pair = |rect: Rect, name: &str, value: &str, face: FontId, ink: Color32| {
            let v = p.layout_no_wrap(value.to_owned(), font.clone(), ink);
            let w = rect.width() - v.size().x - 5.;
            if w >= 10. {
                paint_clamped_text(p, rect.left_center(), name, face, ink, w);
            }
            if v.size().x <= rect.width() {
                p.galley(
                    Align2::RIGHT_CENTER
                        .anchor_size(rect.right_center(), v.size())
                        .min,
                    v,
                    ink,
                );
            }
        };
        if !layout.compact {
            let (total, count) = totals.summary(LegendGroup::Files);
            let w = b.width() - 22.;
            let top = b.min + vec2(11., 2.);
            let h = (layout.header - 12.) * 0.5;
            let row = Rect::from_min_size(top, vec2(w, h));
            let count_label = strings.sb_legend_group_count(false, count);
            let count_text = if b.width() >= 200. && count_label.chars().count() < 15 {
                count_label
            } else {
                troy_model::format_count(count)
            };
            pair(
                row,
                &strings.legend_file_types(),
                &count_text,
                title(ui, if small { 12. } else { 14. }),
                fg,
            );
            pair(
                row.translate(vec2(0., h)),
                scope,
                &format_size(total, unit),
                font.clone(),
                fg,
            );
            let y = b.top() + layout.header - 8.;
            let mut left = top.x;
            for cat in ALL_FILE_CATEGORIES {
                let bytes = totals.bytes[file_category_index(cat)];
                if bytes > 0 {
                    let right = left + w * (bytes as f64 / total as f64) as f32;
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(left, y),
                            egui::pos2(right, y + if small { 4. } else { 7. }),
                        ),
                        0,
                        color(cat),
                    );
                    left = right;
                }
            }
            p.hline(
                b.x_range(),
                b.bottom() - layout.footer,
                egui::Stroke::new(1., to_color32(pal.divider)),
            );
        }
        for group in Self::groups() {
            let hit = layout.hit(group);
            let active = self.active_group == Some(group) || self.pinned == Some(group);
            if active {
                let frame = match group {
                    LegendGroup::Type(cat) => color(cat),
                    _ => accent,
                };
                p.rect_filled(hit.shrink(1.), 5, scale_alpha(accent, 0.15));
                p.rect_stroke(
                    hit,
                    5,
                    egui::Stroke::new(3., frame),
                    egui::StrokeKind::Inside,
                );
            }
            let dot = if layout.compact {
                hit.center()
            } else {
                hit.left_center() + vec2(11., 0.)
            };
            let line = Rect::from_min_max(hit.min + vec2(22., 0.), hit.max - vec2(7., 0.));
            match group {
                LegendGroup::Type(cat) => {
                    let (bytes, count) = totals.summary(group);
                    let opacity = if count == 0 { 0.3 } else { 1. };
                    p.circle_filled(
                        dot,
                        if small { 3.7 } else { 4.6 },
                        scale_alpha(color(cat), opacity),
                    );
                    if !layout.compact {
                        let value = if count == 0 {
                            String::from("—")
                        } else {
                            format_size(bytes, unit)
                        };
                        pair(
                            line,
                            &strings.legend_category_label(cat),
                            &value,
                            font.clone(),
                            scale_alpha(fg, opacity),
                        );
                    }
                }
                LegendGroup::Files | LegendGroup::Folders => {
                    let label = if group == LegendGroup::Folders {
                        p.rect_filled(
                            Rect::from_center_size(dot, vec2(13., 10.)),
                            2,
                            to_color32(folder_tint(pal.is_dark, 1)),
                        );
                        strings.legend_folders()
                    } else {
                        for (i, cat) in ALL_FILE_CATEGORIES[..3].iter().enumerate() {
                            p.rect_filled(
                                Rect::from_center_size(
                                    dot + vec2((i as f32 - 1.) * 4., 0.),
                                    vec2(4., 10.),
                                ),
                                0,
                                color(*cat),
                            );
                        }
                        strings.legend_files()
                    };
                    if !layout.compact {
                        paint_clamped_text(
                            p,
                            line.left_center(),
                            &label,
                            font.clone(),
                            fg,
                            line.width(),
                        );
                    }
                }
            }
        }
    }
}



use super::{
    format_percent, format_size, pos2, scale_alpha, to_color32, vec2, AppState, Color32, FontId,
    MotionPreset, NodeId, Painter, Pos2, Rect, ScanTree, SectorKind, Shape, Stroke, StrokeKind,
    SunburstLayout, SunburstSector, ThemePalette, TroyStrings, Ui, TAU,
};
use crate::map_key::{canonical_legend_palette, file_tint};
use egui::{Galley, Vec2};
use std::sync::Arc;

const DELAY: f64 = 0.125;
const BINS: usize = 2048;
type Obstacles = [Option<Rect>; 4];

#[derive(Default)]
pub(super) struct Callout {
    pin: Option<NodeId>,
    dismissed: Option<NodeId>,
    focus: Option<NodeId>,
    since: f64,
    cache: Option<(PlacementKey, Option<Placement>)>,
}

#[derive(PartialEq)]
struct PlacementKey {
    id: NodeId,
    bounds: Rect,
    center: Pos2,
    radius: f32,
    obstacles: Obstacles,
    sizes: Vec<(Vec2, bool)>,
}

struct Card {
    name: Arc<Galley>,
    info: Arc<Galley>,
    size: Vec2,
}

struct Placement {
    variant: usize,
    rect: Rect,
    line: Vec<Pos2>,
    overlay: bool,
}

impl Callout {
    pub(super) fn pinned(&self) -> Option<NodeId> {
        self.pin
    }

    pub(super) fn invalidate_placement(&mut self) {
        self.cache = None;
    }

    pub(super) fn pause(&mut self, ui: &Ui) {
        self.focus = None;
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.pin = None;
        }
    }

    fn target(
        &mut self,
        hover: Option<NodeId>,
        selected: Option<NodeId>,
        escape: bool,
    ) -> Option<NodeId> {
        let current = hover.or(self.pin).or(selected);
        if escape {
            self.pin = None;
            self.dismissed = hover.or(selected);
            self.focus = None;
            return None;
        }
        if self.dismissed != current {
            self.dismissed = None;
        }
        current.filter(|id| Some(*id) != self.dismissed)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn show(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        response: &egui::Response,
        layout: &SunburstLayout,
        tree: &ScanTree,
        state: &AppState,
        palette: &ThemePalette,
        strings: &dyn TroyStrings,
        hover: Option<NodeId>,
        obstacles: Obstacles,
    ) -> bool {
        let (now, alt, touch, escape) = ui.input(|i| {
            (
                i.time,
                i.modifiers.alt,
                i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Touch {
                            phase: egui::TouchPhase::End,
                            ..
                        }
                    )
                }),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let click = response.clicked() && !crate::selection::modified(ui);
        let pin_click = click && (alt || touch);
        if click {
            self.dismissed = None;
            if !pin_click || hover.is_none() {
                self.pin = None;
            }
        }
        let selected = state.selected_node.filter(|_| !click);
        let Some(id) = self.target(hover, selected, escape) else {
            self.focus = None;
            return false;
        };
        let Some(sector) = layout.sectors.iter().find(|s| s.node_id == Some(id)) else {
            self.focus = None;
            return false;
        };
        let center = pos2(layout.center.x, layout.center.y);
        if !matches!(sector.kind, SectorKind::File | SectorKind::Folder)
            || sector.flags.is_restricted()
            || tree.name(id).is_empty()
        {
            self.focus = None;
            if self.pin == Some(id) {
                self.pin = None;
            }
            return false;
        }
        if pin_click && self.pin == Some(id) {
            self.pin = None;
            self.dismissed = Some(id);
            self.focus = None;
            ui.ctx().request_repaint();
            return alt;
        }
        let instant = self.pin == Some(id) || selected == Some(id) || click;
        if self.focus != Some(id) {
            self.focus = Some(id);
            self.since = if instant { now - DELAY - 0.12 } else { now };
        }
        let elapsed = now - self.since - DELAY;
        if !instant && elapsed < 0. {
            ui.ctx().request_repaint_after_secs((-elapsed) as f32);
            return false;
        }

        let bounds = painter
            .clip_rect()
            .intersect(ui.input(|i| i.content_rect()))
            .shrink(3.);
        if !bounds.is_finite() || bounds.width() < 80. || bounds.height() < 34. {
            return false;
        }
        let pal = canonical_legend_palette(palette);
        let (tint, kind) = if let Some(cat) = sector.file_category {
            (
                to_color32(file_tint(&pal, cat)),
                strings.legend_category_label(cat),
            )
        } else {
            (
                to_color32(pal.accent_primary),
                strings.readout_badge_folder(),
            )
        };
        let fg = to_color32(pal.text_primary);
        let name = tree.name(id);
        let safe_name = if name.chars().any(char::is_control) {
            std::borrow::Cow::Owned(
                name.chars()
                    .flat_map(|c| c.escape_debug())
                    .collect::<String>(),
            )
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        let size = format_size(sector.bytes, state.size_unit);
        let percent = format_percent(sector.bytes, layout.total_bytes);
        let info = painter.layout_no_wrap(
            format!("{kind}  ·  {size}  ·  {percent}"),
            FontId::proportional(12.),
            fg,
        );
        let cards = cards(painter, &safe_name, info, fg, bounds.width());
        let key = PlacementKey {
            id,
            center,
            radius: layout.outer_radius,
            bounds,
            obstacles,
            sizes: cards.iter().map(|c| (c.size, false)).collect(),
        };
        if self.cache.as_ref().is_none_or(|(old, _)| *old != key) {
            let placement = place(&key, sector, layout);
            self.cache = Some((key, placement));
        }
        let Some((_, Some(placement))) = &self.cache else {
            return click && alt;
        };
        let card = &cards[placement.variant];
        let alpha = if instant
            || state.clock.preset() == MotionPreset::Reduced
            || ui.style().animation_time <= 0.
        {
            1.
        } else {
            (elapsed as f32 / 0.12).clamp(0., 1.)
        };
        if alpha < 1. {
            ui.ctx().request_repaint();
        }
        let mut p = painter.with_clip_rect(bounds);
        p.multiply_opacity(alpha);
        paint_card(&p, card, placement, &pal, tint);
        if pin_click && hover == Some(id) {
            self.pin = Some(id);
            ui.ctx().request_repaint();
            return true;
        }
        false
    }
}

fn cards(p: &Painter, name: &str, info: Arc<Galley>, fg: Color32, max_width: f32) -> Vec<Card> {
    let mut cards = Vec::new();
    let font = FontId::proportional(14.);
    let padding = vec2(24., 20.);
    let max_card_w = (max_width - 8.).max(72.);
    for width in [168_f32, 210., 260., 306., 356.] {
        let target_w = width.min(max_card_w);
        let available = (target_w - padding.x).max(48.);
        let title = p.layout(name.to_owned(), font.clone(), fg, available);
        let mut content = title.size();
        content.x = content.x.max(info.size().x).min(max_card_w - padding.x);
        content.y += 5. + info.size().y;
        let size = (content + padding).ceil();
        if size.x <= max_width
            && size.y <= 165.
            && cards.last().is_none_or(|c: &Card| c.size != size)
        {
            cards.push(Card {
                name: title,
                info: info.clone(),
                size,
            });
        }
        if width >= max_card_w || cards.last().is_some_and(|c| c.name.rows.len() == 1) {
            break;
        }
    }
    if cards.is_empty() {
        let available = (max_card_w - padding.x).max(40.);
        let title = p.layout(name.to_owned(), font, fg, available);
        let size = (vec2(
            title.size().x.max(info.size().x).min(available),
            title.size().y + 5. + info.size().y,
        ) + padding)
            .ceil();
        cards.push(Card {
            name: title,
            info,
            size: vec2(size.x.min(max_width), size.y.min(165.)),
        });
    }
    cards
}

fn paint_bubble_backdrop(p: &Painter, rect: Rect, overlay: bool) {
    let layers: &[(f32, u8)] = if overlay {
        &[
            (22., 26),
            (16., 38),
            (11., 52),
            (7., 70),
            (4., 92),
            (1.5, 118),
        ]
    } else {
        &[(14., 18), (9., 28), (5., 42), (2., 60)]
    };
    for &(expand, alpha) in layers {
        let r = (9. + expand * 0.45).round().clamp(9., 24.) as u8;
        p.rect_filled(rect.expand(expand), r, Color32::from_black_alpha(alpha));
    }
}

fn paint_card(
    p: &Painter,
    card: &Card,
    placement: &Placement,
    palette: &ThemePalette,
    tint: Color32,
) {
    let rect = placement.rect;
    let bg = to_color32(palette.surface);
    let fg = to_color32(palette.text_primary);
    p.add(Shape::line(
        placement.line.clone(),
        Stroke::new(4.2, Color32::from_black_alpha(if placement.overlay { 165 } else { 115 })),
    ));
    p.add(Shape::line(
        placement.line.clone(),
        Stroke::new(3.0, scale_alpha(bg, 0.95)),
    ));
    p.add(Shape::line(placement.line.clone(), Stroke::new(1.6, tint)));
    p.circle(placement.line[0], 4., tint, Stroke::new(1.6, bg));
    paint_bubble_backdrop(p, rect, placement.overlay);
    p.rect_filled(rect, 9, bg);
    p.rect_stroke(rect, 9, Stroke::new(3., tint), StrokeKind::Inside);
    let at = rect.min + vec2(12., 10.);
    p.galley(at, card.name.clone(), fg);
    p.galley(at + vec2(0., card.name.size().y + 5.), card.info.clone(), fg);
}

struct Field {
    rect: Rect,
    step: f32,
    cols: usize,
    rows: usize,
    sum: Vec<u32>,
}

impl Field {
    fn new(key: &PlacementKey, layout: &SunburstLayout) -> Self {
        let rect = key.bounds;
        let step = 5_f32.max(rect.width().max(rect.height()) / 400.);
        let cols = (rect.width() / step).floor() as usize;
        let rows = (rect.height() / step).floor() as usize;
        let mut sum = vec![0u32; (cols + 1) * (rows + 1)];
        let mut envelope = [layout.inner_radius; BINS];
        let bins = BINS as f32 / TAU;
        let pad = step * 0.8 + 4.;
        for s in &layout.sectors {
            let spread = (pad / s.outer_radius.max(pad)).asin();
            let first = ((s.start_angle - spread) * bins).floor() as i32;
            let last = ((s.end_angle + spread) * bins).ceil() as i32;
            for bin in first..=last {
                let r = &mut envelope[bin.rem_euclid(BINS as i32) as usize];
                *r = (*r).max(s.outer_radius);
            }
        }
        let mut field = Self {
            rect,
            step,
            cols,
            rows,
            sum: Vec::new(),
        };
        let stride = cols + 1;
        for y in 0..rows {
            let mut count = 0;
            for x in 0..cols {
                let pt = field.point(y * cols + x);
                let delta = pt - key.center;
                let bin = (delta.y.atan2(delta.x).rem_euclid(TAU) * bins) as usize % BINS;
                let blocked = delta.length() <= envelope[bin] + pad
                    || key
                        .obstacles
                        .iter()
                        .flatten()
                        .any(|r| r.expand(pad).contains(pt));
                count += u32::from(blocked);
                sum[(y + 1) * stride + x + 1] = sum[y * stride + x + 1] + count;
            }
        }
        field.sum = sum;
        field
    }

    fn point(&self, index: usize) -> Pos2 {
        self.rect.min
            + vec2(
                (index % self.cols) as f32 + 0.5,
                (index / self.cols) as f32 + 0.5,
            ) * self.step
    }

    fn cell(&self, p: Pos2) -> Option<usize> {
        if !self.rect.contains(p) {
            return None;
        }
        let d = (p - self.rect.min) / self.step;
        let (x, y) = (d.x as usize, d.y as usize);
        (x < self.cols && y < self.rows).then_some(y * self.cols + x)
    }

    fn clear(&self, x: usize, y: usize, w: usize, h: usize) -> bool {
        if x + w > self.cols || y + h > self.rows {
            return false;
        }
        let stride = self.cols + 1;
        let lo = y * stride + x;
        let hi = (y + h) * stride + x;
        self.sum[hi + w] + self.sum[lo] == self.sum[hi] + self.sum[lo + w]
    }

    fn clear_path(&self, a: Pos2, b: Pos2) -> bool {
        let steps = (a.distance(b) / 2.).ceil() as usize;
        (1..steps).all(|i| {
            self.cell(a.lerp(b, i as f32 / steps as f32))
                .is_some_and(|k| self.clear(k % self.cols, k / self.cols, 1, 1))
        })
    }
}

fn angular_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}

fn ray_matches_radial_edge(angle: f32, sector: &SunburstSector, layout: &SunburstLayout) -> bool {
    const OWN_EDGE_MIN_SEP: f32 = 0.08;
    const CHILD_EDGE_MIN_SEP: f32 = 0.04;
    if sector.angular_span() < TAU - 1e-3
        && (angular_diff(angle, sector.start_angle) < OWN_EDGE_MIN_SEP
            || angular_diff(angle, sector.end_angle) < OWN_EDGE_MIN_SEP)
    {
        return true;
    }
    layout.sectors.iter().any(|other| {
        other.ring > sector.ring
            && other.outer_radius > sector.outer_radius
            && other.angular_span() < TAU - 1e-3
            && (angular_diff(angle, other.start_angle) < CHILD_EDGE_MIN_SEP
                || angular_diff(angle, other.end_angle) < CHILD_EDGE_MIN_SEP)
    })
}

fn place(
    key: &PlacementKey,
    sector: &SunburstSector,
    layout: &SunburstLayout,
) -> Option<Placement> {
    if key.sizes.is_empty() {
        return None;
    }
    let field = Field::new(key, layout);
    let stride = field.cols;
    let len = stride * field.rows;
    let mut prev = vec![usize::MAX; len];
    let mut distance = vec![0_f32; len];
    let mut queue = std::collections::VecDeque::new();
    let mut sources = Vec::new();
    let limit = (key.radius * 0.85).clamp(125., 280.);
    let span = sector.angular_span();
    let fractions: &[f32] = &[0.5, 0.28, 0.72];
    for &fraction in fractions {
        let anchor_angle = sector.start_angle + fraction * span;
        let anchor_dir = Vec2::angled(anchor_angle);
        let origin = key.center + anchor_dir * (sector.outer_radius - 3.);
        if !key.bounds.shrink(4.).contains(origin) {
            continue;
        }
        let ray_angles: [Option<f32>; 3] = if ray_matches_radial_edge(anchor_angle, sector, layout)
        {
            [
                Some(anchor_angle + 0.26),
                Some(anchor_angle - 0.26),
                Some(anchor_angle + 0.42),
            ]
        } else {
            [Some(anchor_angle), None, None]
        };
        for ray_angle in ray_angles.into_iter().flatten() {
            let dir = Vec2::angled(ray_angle);
            let mut d = 0.;
            while d <= limit {
                let pt = origin + dir * d;
                if key
                    .obstacles
                    .iter()
                    .flatten()
                    .any(|r| r.expand(5.).contains(pt))
                {
                    break;
                }
                let Some(k) = field.cell(pt) else { break };
                if field.clear(k % stride, k / stride, 1, 1) {
                    let cell_pt = field.point(k);
                    let seg_angle = (cell_pt - origin).angle();
                    let overlaps_edge = sector.angular_span() < TAU - 1e-3
                        && (angular_diff(seg_angle, sector.start_angle) < 0.06
                            || angular_diff(seg_angle, sector.end_angle) < 0.06);
                    if !overlaps_edge && prev[k] == usize::MAX {
                        sources.push((k, origin));
                        prev[k] = k;
                        distance[k] = d;
                        queue.push_back(k);
                    }
                    break;
                }
                d += 2.;
            }
        }
    }
    let mut best = None;
    let mut score = f32::INFINITY;
    while let Some(k) = queue.pop_front() {
        let dist = distance[k];
        if dist > limit || dist > score {
            continue;
        }
        let x = (k % stride) as i32;
        let y = (k / stride) as i32;
        if dist >= 26. {
            for (variant, &(size, compact)) in key.sizes.iter().enumerate() {
                let base = dist + size.y * 0.55 + size.x * 0.05 + if compact { 38. } else { 0. };
                if base >= score {
                    continue;
                }
                let w = (size.x / field.step).ceil() as i32;
                let h = (size.y / field.step).ceil() as i32;
                for offset in [0.5, 0.2, 0.8] {
                    let left = x - (w as f32 * offset) as i32;
                    let top = y - (h as f32 * offset) as i32;
                    for (a, b) in [(left, y + 1), (left, y - h), (x + 1, top), (x - w, top)] {
                        if a < 0
                            || b < 0
                            || !field.clear(a as usize, b as usize, w as usize, h as usize)
                        {
                            continue;
                        }
                        let rank = base + (offset - 0.5).abs() * 12.;
                        if rank < score {
                            score = rank;
                            let min = field.rect.min + vec2(a as f32, b as f32) * field.step;
                            best = Some((k, variant, Rect::from_min_size(min, size)));
                        }
                    }
                }
            }
        }
        for (dx, dy) in [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (-1, -1),
        ] {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || !field.clear(nx as usize, ny as usize, 1, 1) {
                continue;
            }
            let next = ny as usize * stride + nx as usize;
            if prev[next] != usize::MAX {
                continue;
            }
            prev[next] = k;
            distance[next] = dist
                + if dx == 0 || dy == 0 {
                    field.step
                } else {
                    field.step * std::f32::consts::SQRT_2
                };
            queue.push_back(next);
        }
    }
    let Some((mut k, variant, rect)) = best else {
        return place_overlay(key, sector, layout);
    };
    let closest = rect.clamp(field.point(k));
    let mut back = vec![if closest.x == rect.left() || closest.x == rect.right() {
        pos2(
            closest.x,
            closest.y.clamp(rect.top() + 8., rect.bottom() - 8.),
        )
    } else {
        pos2(
            closest.x.clamp(rect.left() + 8., rect.right() - 8.),
            closest.y,
        )
    }];
    loop {
        back.push(field.point(k));
        if prev[k] == k {
            break;
        }
        k = prev[k];
    }
    let (_, origin) = sources.into_iter().find(|&(src, _)| src == k)?;
    let mut line = vec![origin, field.point(k)];
    let mut i = back.len() - 1;
    while i > 0 {
        let next = (0..i)
            .find(|&j| field.clear_path(back[i], back[j]))
            .unwrap_or(i - 1);
        line.push(back[next]);
        i = next;
    }
    Some(Placement {
        variant,
        rect,
        line,
        overlay: false,
    })
}

fn clamp_rect_inside(rect: Rect, bounds: Rect) -> Rect {
    let w = rect.width().min(bounds.width());
    let h = rect.height().min(bounds.height());
    let min_x = rect.min.x.clamp(bounds.min.x, (bounds.max.x - w).max(bounds.min.x));
    let min_y = rect.min.y.clamp(bounds.min.y, (bounds.max.y - h).max(bounds.min.y));
    Rect::from_min_size(pos2(min_x, min_y), vec2(w, h))
}

fn place_overlay(
    key: &PlacementKey,
    sector: &SunburstSector,
    layout: &SunburstLayout,
) -> Option<Placement> {
    let (variant, &(size, _)) = key.sizes.iter().enumerate().next()?;
    let safe_bounds = key.bounds.shrink(6.);
    if safe_bounds.width() < 40. || safe_bounds.height() < 24. {
        return None;
    }
    let span = sector.angular_span();
    let anchor_angle = sector.start_angle + 0.5 * span;
    let anchor_dir = Vec2::angled(anchor_angle);
    let raw_origin = key.center + anchor_dir * ((sector.inner_radius + sector.outer_radius) * 0.5).max(sector.outer_radius - 6.);
    let origin = safe_bounds.clamp(raw_origin);
    let ray_angles: [f32; 4] = if ray_matches_radial_edge(anchor_angle, sector, layout) {
        [
            anchor_angle + 0.34,
            anchor_angle - 0.34,
            anchor_angle + 0.62,
            anchor_angle - 0.62,
        ]
    } else {
        [
            anchor_angle,
            anchor_angle + 0.34,
            anchor_angle - 0.34,
            anchor_angle + std::f32::consts::PI,
        ]
    };
    let mut best: Option<(f32, Rect, Pos2)> = None;
    for angle in ray_angles {
        let dir = Vec2::angled(angle);
        for dist in [28_f32, 42., 60.] {
            let tip = origin + dir * dist;
            let raw_center = tip + dir * (size.x.max(size.y) * 0.35);
            let rect = clamp_rect_inside(Rect::from_center_size(raw_center, size), safe_bounds);
            let closest = rect.clamp(origin);
            let target = if closest.x == rect.left() || closest.x == rect.right() {
                pos2(
                    closest.x,
                    closest.y.clamp(rect.top() + 8., rect.bottom() - 8.),
                )
            } else {
                pos2(
                    closest.x.clamp(rect.left() + 8., rect.right() - 8.),
                    closest.y,
                )
            };
            let delta = target - origin;
            let len = delta.length();
            let overlaps_edge = len > 1.
                && span < TAU - 1e-3
                && (angular_diff(delta.angle(), sector.start_angle) < 0.06
                    || angular_diff(delta.angle(), sector.end_angle) < 0.06);
            let covers_origin = rect.expand(4.).contains(origin);
            let penalty = if covers_origin { 500. } else { 0. }
                + if overlaps_edge { 250. } else { 0. }
                + (len - 34.).abs();
            if best.as_ref().is_none_or(|(b, _, _)| penalty < *b) {
                best = Some((penalty, rect, target));
            }
        }
    }
    let (_, rect, target) = best?;
    Some(Placement {
        variant,
        rect,
        line: vec![origin, target],
        overlay: true,
    })
}



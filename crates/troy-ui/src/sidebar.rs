//! Synchronized right-hand Sidebar with bidirectional Sunburst hover,
//! proportional bars, type markers, `…smaller objects…` expansion, and context menu.

use crate::selection;
use crate::widgets::{hover, icon, line, title, Icon};
use egui::{pos2, vec2, Align2, FontId, Rect, ScrollArea, Sense, Stroke, Ui, Vec2};
use troy_model::{format_size, NodeId, ThemePalette};
use troy_state::{AppState, SidebarItem, SidebarMarker};

use crate::theme::{scale_alpha, to_color32};

/// User action emitted by [`show_sidebar`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarAction {
    Hover(Option<NodeId>),
    Select(Option<NodeId>),
    SetMarks(Vec<NodeId>, bool),
    DrillDown(NodeId),
    ExpandSmallerObjects,
    CloseSmallerObjects,
    StageToCollector(NodeId),
    Unstage(NodeId),
    QuickPreview(NodeId),
    RevealInFileManager(NodeId),
    RescanFolder(NodeId),
}

/// Renders the synchronized Sidebar panel (minimum 280 px wide).
pub fn show_sidebar(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<SidebarAction> {
    show_sidebar_with_policy(ui, state, palette, None)
}

pub(crate) fn show_sidebar_with_policy(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
) -> Vec<SidebarAction> {
    let mut actions = Vec::new();
    let items = state.sidebar_items();

    let root = state
        .tree
        .as_ref()
        .map_or("Folder", |t| t.name(state.current_root));
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::hover());
    let expanded = state.smaller_objects_parent == Some(state.current_root);
    line(
        ui.painter(),
        header.left_center() + vec2(7., 0.),
        header.width() - if expanded { 152. } else { 12. },
        root,
        title(ui, 19.),
        to_color32(palette.text_primary),
    );
    if expanded {
        let btn = Rect::from_center_size(header.right_center() - vec2(70., 0.), vec2(140., 30.));
        if ui.put(btn, egui::Button::new("Collapse smaller")).clicked() {
            actions.push(SidebarAction::CloseSmallerObjects);
        }
    }
    ui.separator();
    if items.is_empty() {
        ui.add_space(24.);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Empty folder (0 B)").color(to_color32(palette.text_secondary)),
            );
        });
        return actions;
    }
    let mut any_hovered = false;
    let mut gesture = RowGesture::default();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 5.).max(1.));
            let top = ui.next_widget_position().y;
            let stride = 42. + ui.spacing().item_spacing.y;
            let mut folder_rank = 0;
            for (index, item) in items.iter().enumerate() {
                let color_index = if item.flags.is_dir()
                    && !item.flags.is_hidden_space()
                    && !item.flags.is_restricted()
                {
                    let rank = folder_rank;
                    folder_rank += 1;
                    rank
                } else {
                    index
                };
                any_hovered |= render_sidebar_row(
                    ui,
                    item,
                    state,
                    palette,
                    color_index,
                    policy,
                    &mut actions,
                    &mut gesture,
                );
            }
            let drag_key =
                ui.scope_id()
                    .with(("row_drag", state.tree_revision, state.current_root));
            let (pos, down, released, cancel) = ui.input(|i| {
                (
                    i.pointer.interact_pos(),
                    i.pointer.primary_down(),
                    i.pointer.primary_released(),
                    i.key_pressed(egui::Key::Escape) || !i.focused,
                )
            });
            let start = ui.data_mut(|d| {
                if let Some(id) = gesture.start {
                    d.insert_temp(drag_key, id);
                }
                let saved = d.get_temp::<NodeId>(drag_key);
                if cancel || !down {
                    d.remove::<NodeId>(drag_key);
                }
                saved.filter(|_| !cancel && (down || released))
            });
            if let Some((from, pos)) = start.zip(pos).filter(|(_, p)| ui.clip_rect().contains(*p)) {
                let Some(first) = items.iter().position(|item| item.node_id == Some(from)) else {
                    return;
                };
                let last = (((pos.y - top) / stride) as usize).min(items.len() - 1);
                let mark = !state.collector.contains_node(from);
                let mut ids = Vec::new();
                for (index, item) in items
                    .iter()
                    .enumerate()
                    .take(first.max(last) + 1)
                    .skip(first.min(last))
                {
                    let Some(id) = item
                        .node_id
                        .filter(|&id| selection::available(state, id, policy))
                    else {
                        continue;
                    };
                    let y = top + stride * index as f32;
                    let rect = Rect::from_min_size(
                        pos2(ui.min_rect().left(), y),
                        vec2(ui.available_width(), 42.),
                    );
                    let color = if mark {
                        crate::theme::staged_color(palette)
                    } else {
                        to_color32(palette.accent_primary)
                    };
                    ui.painter().rect_filled(rect, 8, scale_alpha(color, 0.13));
                    ui.painter().rect_stroke(
                        rect,
                        8,
                        Stroke::new(1.5, color),
                        egui::StrokeKind::Inside,
                    );
                    ids.push(id);
                }
                if released {
                    actions.push(SidebarAction::Select(Some(from)));
                    actions.push(SidebarAction::SetMarks(ids, mark));
                }
            }
            if let Some(target) = gesture.shift {
                let order: Vec<_> = items.iter().filter_map(|item| item.node_id).collect();
                let (anchor, ids) = selection::range(&order, state, target, policy);
                actions.push(SidebarAction::Select(Some(anchor)));
                actions.push(SidebarAction::SetMarks(ids, true));
            }
        });
    if !any_hovered && ui.ui_contains_pointer() && state.hovered_node.is_some() {
        actions.push(SidebarAction::Hover(None));
    }
    actions
}

#[derive(Default)]
struct RowGesture {
    start: Option<NodeId>,
    shift: Option<NodeId>,
}

#[allow(clippy::too_many_arguments)]
fn render_sidebar_row(
    ui: &mut Ui,
    item: &SidebarItem,
    state: &AppState,
    palette: &ThemePalette,
    color_index: usize,
    policy: Option<&dyn troy_platform::SystemPathsPolicy>,
    actions: &mut Vec<SidebarAction>,
    gesture: &mut RowGesture,
) -> bool {
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let category = troy_model::FileCategory::from_name(&item.name);
    let entry_tint = to_color32(
        if item.flags.is_dir() {
            troy_model::folder_color(troy_model::top_level_hue(color_index), 0, palette.is_dark)
        } else {
            palette.map_file_color(category, 0, color_index)
        }
        .to_srgba8(),
    );
    let (glyph, tint, kind) = match item.marker {
        SidebarMarker::Folder => (Icon::Folder, entry_tint, "Folder"),
        SidebarMarker::File => (Icon::File, entry_tint, category.label()),
        SidebarMarker::HardLinkPrimary => (Icon::Link, entry_tint, "Hard link"),
        SidebarMarker::HardLinkSecondary => (Icon::Link, muted, "Additional hard link"),
        SidebarMarker::Symlink => (Icon::Link, entry_tint, "Symbolic link"),
        SidebarMarker::Restricted => (
            Icon::Lock,
            to_color32(ThemePalette::admin_overlay(palette.is_dark).accent_primary),
            "Restricted",
        ),
        SidebarMarker::HiddenSpace => (
            Icon::Lock,
            to_color32(ThemePalette::admin_overlay(palette.is_dark).accent_primary),
            "Hidden space",
        ),
        SidebarMarker::SmallerObjectsGroup => (
            Icon::More,
            to_color32(
                palette
                    .grouped_color(troy_model::top_level_hue(0))
                    .to_srgba8(),
            ),
            "Smaller items",
        ),
    };
    let over = row.contains_pointer();
    let directory =
        item.flags.is_dir() || item.flags.is_hidden_space() || item.flags.is_restricted();
    let covered = state
        .tree
        .as_ref()
        .and_then(|t| state.collector.covering_node(t, state.current_root))
        .is_some();
    let staged = item.is_staged || covered;
    let orange = crate::theme::staged_color(palette);
    let tint = if staged { orange } else { tint };
    let protected =
        if let (Some(tree), Some(id), Some(policy)) = (&state.tree, item.node_id, policy) {
            policy.check(&tree.full_path(id)).is_err()
        } else {
            false
        };
    let may_toggle = !covered
        && !state.collector.is_countdown_active()
        && (item.is_staged
            || !(protected
                || item.flags.is_hidden_space()
                || item.flags.is_protected()
                || item.flags.is_hardlink_secondary()));
    let toggle_label = if covered {
        "Included with a marked parent"
    } else if item.is_staged {
        "Remove from Collector"
    } else if protected {
        "Protected path"
    } else if !may_toggle {
        "Cannot add to Collector"
    } else {
        "Mark for deletion"
    };
    let mut body = rect;
    body.max.x -= if item.is_smaller_group {
        0.
    } else if directory {
        66.
    } else {
        34.
    };
    let resp = ui.interact(body, row.id.with("body"), Sense::click_and_drag());
    let active = hover(
        ui,
        resp.id,
        item.is_hovered || item.is_selected || over || resp.has_focus(),
    );
    let p = ui.painter();
    p.rect_filled(
        rect,
        8,
        scale_alpha(
            tint,
            if staged {
                0.18 + 0.10 * active
            } else {
                0.13 * active
            },
        ),
    );
    if staged {
        p.rect_stroke(
            rect,
            8,
            Stroke::new(1., scale_alpha(orange, 0.65)),
            egui::StrokeKind::Inside,
        );
    }
    let y = rect.center().y - 3.;
    icon(p, pos2(rect.left() + 18., y), glyph, tint);
    let size_text = format_size(
        if item.marker == SidebarMarker::HardLinkSecondary {
            0
        } else {
            item.allocated_bytes
        },
        state.size_unit,
    );
    let end = body.right() - 5.;
    let size = p.text(
        pos2(end, y),
        Align2::RIGHT_CENTER,
        &size_text,
        title(ui, 13.),
        muted.lerp_to_gamma(primary, active),
    );
    let x = rect.left() + 36.;
    let name = if item.is_smaller_group {
        format!("Smaller items ({})", item.smaller_count)
    } else {
        item.name.clone()
    };
    line(
        p,
        pos2(x, y),
        size.left() - x - 10.,
        &name,
        FontId::proportional(14.),
        primary,
    );
    let track = Rect::from_min_size(pos2(x, rect.bottom() - 7.), vec2((end - x).max(1.), 3.));
    p.rect_filled(track, 2, scale_alpha(primary, 0.06));
    if item.fraction_of_root > 0. {
        let w = (track.width() * item.fraction_of_root.clamp(0., 1.)).max(3.);
        p.rect_filled(
            Rect::from_min_size(track.min, vec2(w, 3.)),
            2,
            scale_alpha(tint, 0.8 + 0.2 * active),
        );
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name}, {size_text}"))
    });
    let hint = if directory && may_toggle {
        toggle_label
    } else if directory {
        "Open folder"
    } else {
        "Select"
    };
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{kind}  ·  {name}  ·  {:.1}%  ·  {hint}",
            item.fraction_of_root * 100.
        ));
    if let Some(node_id) = item.node_id {
        let toggle = if item.is_staged {
            SidebarAction::Unstage(node_id)
        } else {
            SidebarAction::StageToCollector(node_id)
        };
        let plus = Rect::from_center_size(rect.right_center() - vec2(17., 0.), Vec2::splat(30.));
        let response = ui.interact(
            plus,
            row.id.with("toggle"),
            if may_toggle {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                may_toggle,
                format!("{toggle_label} {name}"),
            )
        });
        let k = hover(ui, response.id, response.hovered() || response.has_focus());
        p.rect_filled(
            plus.shrink(3.),
            7,
            scale_alpha(
                if staged { orange } else { accent },
                if staged { 0.25 } else { 0.06 } + k * 0.16,
            ),
        );
        icon(
            p,
            plus.center(),
            if !may_toggle {
                Icon::Lock
            } else if staged {
                Icon::Check
            } else {
                Icon::Plus
            },
            if staged {
                orange
            } else {
                muted.lerp_to_gamma(accent, k)
            },
        );
        if may_toggle && resp.drag_started_by(egui::PointerButton::Primary) {
            gesture.start = Some(node_id);
        }
        if may_toggle
            && (response.clicked() || ((directory || selection::modified(ui)) && resp.clicked()))
        {
            if ui.input(|i| i.modifiers.shift) {
                gesture.shift = Some(node_id);
            } else {
                actions.push(SidebarAction::Select(Some(node_id)));
                actions.push(toggle.clone());
            }
        }
        response
            .on_hover_cursor(if may_toggle {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Default
            })
            .on_hover_text(toggle_label);

        if directory {
            let arrow = plus.translate(vec2(-32., 0.));
            let open = ui
                .interact(arrow, row.id.with("open"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            open.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Open {name}"))
            });
            let k = hover(ui, open.id, open.hovered() || open.has_focus());
            p.rect_filled(arrow, 7, scale_alpha(accent, k * 0.14));
            icon(
                p,
                arrow.center() + vec2(2. * k, 0.),
                Icon::Right,
                muted.lerp_to_gamma(accent, k),
            );
            if open.clicked() || (!may_toggle && resp.clicked() && !selection::modified(ui)) {
                actions.push(SidebarAction::DrillDown(node_id));
            }
            open.on_hover_text("Open folder");
        }
        resp.context_menu(|ui| {
            if directory && ui.button("Open folder").clicked() {
                actions.push(SidebarAction::DrillDown(node_id));
                ui.close();
            }
            if ui
                .add_enabled(may_toggle, egui::Button::new(toggle_label))
                .clicked()
            {
                actions.push(toggle);
                ui.close();
            }
            if !item.flags.is_hidden_space() && ui.button("Quick Preview").clicked() {
                actions.push(SidebarAction::QuickPreview(node_id));
                ui.close();
            }
            if !item.flags.is_hidden_space() && ui.button("Reveal in File Manager").clicked() {
                actions.push(SidebarAction::RevealInFileManager(node_id));
                ui.close();
            }
            if item.flags.is_dir() && ui.button("Rescan Folder").clicked() {
                actions.push(SidebarAction::RescanFolder(node_id));
                ui.close();
            }
        });
    }

    if over && state.hovered_node != item.node_id {
        actions.push(SidebarAction::Hover(item.node_id));
    }

    if resp.clicked() {
        if item.is_smaller_group {
            actions.push(SidebarAction::ExpandSmallerObjects);
        } else if let Some(node_id) = item.node_id {
            if !directory && !selection::modified(ui) {
                actions.push(SidebarAction::Select(Some(node_id)));
            }
        }
    }

    over
}

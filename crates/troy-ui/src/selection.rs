//! Shared rules for marking visible rows and wedges.
use troy_model::NodeId;
use troy_platform::SystemPathsPolicy;
use troy_state::AppState;

pub(crate) fn available(
    state: &AppState,
    id: NodeId,
    policy: Option<&dyn SystemPathsPolicy>,
) -> bool {
    let Some(tree) = &state.tree else {
        return false;
    };
    if state.collector.is_countdown_active() || id == NodeId::ROOT {
        return false;
    }
    if state.collector.covering_in_flight_node(tree, id).is_some() {
        return false;
    }
    if let Some(owner) = state.collector.covering_node(tree, id) {
        return owner == id;
    }
    tree.node(id).is_some_and(|node| {
        let flags = node.flags;
        !(flags.is_hidden_space()
            || flags.is_removed()
            || flags.is_protected()
            || flags.is_hardlink_secondary())
            && policy.is_none_or(|p| p.check(&tree.full_path(id)).is_ok())
    })
}

/// Shift uses display order, never scan IDs. A missing anchor starts a new range.
pub(crate) fn range(
    ordered: &[NodeId],
    state: &AppState,
    target: NodeId,
    policy: Option<&dyn SystemPathsPolicy>,
) -> (NodeId, Vec<NodeId>) {
    let Some(end) = ordered.iter().position(|&id| id == target) else {
        return (target, Vec::new());
    };
    let start = ordered
        .iter()
        .position(|&id| Some(id) == state.selected_node)
        .unwrap_or(end);
    let ids = ordered[start.min(end)..=start.max(end)]
        .iter()
        .copied()
        .filter(|&id| available(state, id, policy))
        .collect();
    (ordered[start], ids)
}

pub(crate) fn modified(ui: &egui::Ui) -> bool {
    ui.input(|i| i.modifiers.shift || i.modifiers.ctrl || i.modifiers.command)
}

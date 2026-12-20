//! Platform-independent keyboard shortcut mapping (Windows / Linux).

/// Platform-independent logical key codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Enter,
    Backspace,
    Escape,
    Space,
    Delete,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    F5,
    Char(char),
}

/// Active keyboard modifier flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
    };
    pub const CTRL: Self = Self {
        ctrl: true,
        alt: false,
        shift: false,
    };
    pub const ALT: Self = Self {
        ctrl: false,
        alt: true,
        shift: false,
    };
    pub const SHIFT: Self = Self {
        ctrl: false,
        alt: false,
        shift: true,
    };
    pub const CTRL_SHIFT: Self = Self {
        ctrl: true,
        alt: false,
        shift: true,
    };
}

/// Semantic UI actions mapped from keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    DrillDown,
    StepUp,
    HistoryBack,
    HistoryForward,
    SidebarPrev,
    SidebarNext,
    SidebarPageUp,
    SidebarPageDown,
    SidebarHome,
    SidebarEnd,
    ToggleQuickPreview,
    RevealInFileManager,
    ToggleCollector,
    StageSelected,
    TriggerDelete,
    CancelAction,
    RescanCurrent,
    RescanAll,
    ReturnToOverview,
    ToggleAltPurgeable,
}

/// Maps `(modifiers, key)` to a semantic [`ShortcutAction`], if bound.
#[must_use]
pub fn map_shortcut(modifiers: Modifiers, key: KeyCode) -> Option<ShortcutAction> {
    let ch = match key {
        KeyCode::Char(c) => Some(c.to_ascii_lowercase()),
        _ => None,
    };

    if modifiers.ctrl && modifiers.shift && !modifiers.alt {
        return match (key, ch) {
            (_, Some('r')) => Some(ShortcutAction::RescanAll),
            (_, Some('o')) => Some(ShortcutAction::ReturnToOverview),
            _ => None,
        };
    }

    if modifiers.ctrl && !modifiers.alt && !modifiers.shift {
        return match (key, ch) {
            (KeyCode::Backspace, _) => Some(ShortcutAction::StageSelected),
            (KeyCode::Enter, _) => Some(ShortcutAction::RevealInFileManager),
            (_, Some('d')) => Some(ShortcutAction::ToggleCollector),
            (_, Some('r')) => Some(ShortcutAction::RescanCurrent),
            (_, Some('h')) => Some(ShortcutAction::ReturnToOverview),
            (KeyCode::Delete, _) => Some(ShortcutAction::TriggerDelete),
            _ => None,
        };
    }

    if modifiers.alt && !modifiers.ctrl && !modifiers.shift {
        return match key {
            KeyCode::Up => Some(ShortcutAction::StepUp),
            KeyCode::Left => Some(ShortcutAction::HistoryBack),
            KeyCode::Right => Some(ShortcutAction::HistoryForward),
            _ => None,
        };
    }

    if modifiers.shift && !modifiers.ctrl && !modifiers.alt {
        return match key {
            KeyCode::F5 => Some(ShortcutAction::RescanAll),
            KeyCode::Delete => Some(ShortcutAction::TriggerDelete),
            _ => None,
        };
    }

    if !modifiers.ctrl && !modifiers.alt && !modifiers.shift {
        return match key {
            KeyCode::Enter => Some(ShortcutAction::DrillDown),
            KeyCode::Backspace => Some(ShortcutAction::StepUp),
            KeyCode::Escape => Some(ShortcutAction::CancelAction),
            KeyCode::Space => Some(ShortcutAction::ToggleQuickPreview),
            KeyCode::Delete => Some(ShortcutAction::StageSelected),
            KeyCode::Up => Some(ShortcutAction::SidebarPrev),
            KeyCode::Down => Some(ShortcutAction::SidebarNext),
            KeyCode::PageUp => Some(ShortcutAction::SidebarPageUp),
            KeyCode::PageDown => Some(ShortcutAction::SidebarPageDown),
            KeyCode::Home => Some(ShortcutAction::SidebarHome),
            KeyCode::End => Some(ShortcutAction::SidebarEnd),
            KeyCode::F5 => Some(ShortcutAction::RescanCurrent),
            _ => None,
        };
    }

    None
}



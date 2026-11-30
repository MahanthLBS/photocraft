//! Photoshop's Keyboard Shortcuts for Panel Menus: the panels' flyout commands that run as they
//! are (no params). They sit in no menu and have no key of their own, but any can be bound in
//! Edit › Keyboard Shortcuts, found in Edit › Search and matched by a `.kys` row.

/// Panel (as a one-level menu path), command id; by panel, in each panel menu's order.
pub const PANEL_COMMANDS: &[(&[&str], &str)] = &[
    (&["Channels"], "channel.new"),
    (&["Channels"], "channel.delete"),
    (&["Channels"], "channel.newSpot"),
    (&["Channels"], "channel.mergeSpot"),
    (&["Channels"], "channel.options"),
    (&["Channels"], "channel.split"),
    (&["Channels"], "channel.merge"),
    (&["Clone Source"], "cloneSource.resetTransform"),
    (&["History"], "history.stepForward"),
    (&["History"], "history.stepBackward"),
    (&["History"], "history.newSnapshot"),
    (&["History"], "history.deleteState"),
    (&["History"], "history.clear"),
    (&["History"], "history.newDocument"),
    (&["History"], "history.options"),
    (&["Info"], "view.colorSamplers.clear"),
    (&["Layer Comps"], "layerComp.new"),
    (&["Layer Comps"], "layerComp.update"),
    (&["Layer Comps"], "layerComp.previous"),
    (&["Layer Comps"], "layerComp.next"),
    (&["Layer Comps"], "layerComp.restoreLastDocumentState"),
    (&["Paths"], "select.toWorkPath"),
    (&["Paths"], "path.fill"),
    (&["Paths"], "path.stroke"),
    (&["Timeline"], "timeline.playPause"),
    (&["Timeline"], "timeline.previousFrame"),
    (&["Timeline"], "timeline.nextFrame"),
    (&["Timeline"], "timeline.back10Frames"),
    (&["Timeline"], "timeline.forward10Frames"),
    (&["Timeline"], "timeline.firstFrame"),
    (&["Timeline"], "timeline.lastFrame"),
    (&["Timeline"], "timeline.setFrame"),
    (&["Timeline"], "timeline.setWorkAreaStart"),
    (&["Timeline"], "timeline.setWorkAreaEnd"),
    (&["Timeline"], "timeline.resetWorkArea"),
    (&["Timeline"], "timeline.toggleLoop"),
    (&["Timeline"], "timeline.create"),
    (&["Timeline"], "timeline.delete"),
];

/// The panel whose menu holds command `id`, as a menu path.
pub fn panel_menu(id: &str) -> Option<&'static [&'static str]> {
    if let Some((panel, _)) = PANEL_COMMANDS.iter().find(|(_, c)| *c == id) {
        return Some(*panel);
    }
    (id.starts_with("timeline.") && unlisted_timeline().any(|c| c == id)).then_some(&["Timeline"])
}

/// The panel commands that exist: (id, label, panel as a menu path), in [`PANEL_COMMANDS`] order.
pub fn panel_commands() -> impl Iterator<Item = (&'static str, &'static str, &'static [&'static str])> {
    let timeline: &[&str] = &["Timeline"];
    PANEL_COMMANDS.iter().copied().chain(unlisted_timeline().map(move |id| (timeline, id))).filter_map(|(panel, id)| Some((id, label(id)?, panel)))
}

/// Further Timeline commands that take no params: new ones can be bound without listing them here.
fn unlisted_timeline() -> impl Iterator<Item = &'static str> {
    let listed = |id: &str| PANEL_COMMANDS.iter().any(|(_, c)| *c == id);
    crate::command_specs()
        .iter()
        .filter(move |c| {
            c.id.starts_with("timeline.") && c.id != "timeline.info" && c.params.starts_with("{}") && c.menu.is_empty() && c.shortcut.is_none() && !listed(c.id)
        })
        .map(|c| c.id)
}

fn label(id: &str) -> Option<&'static str> {
    crate::commands::find(id).map(|c| c.label).or_else(|| crate::shell_commands::SHELL_COMMANDS.iter().find(|c| c.0 == id).map(|c| c.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_panel_command_exists_once_without_a_menu_or_key() {
        let mut ids: Vec<&str> = panel_commands().map(|c| c.0).collect();
        assert!(PANEL_COMMANDS.iter().all(|(_, id)| ids.contains(id)), "every id is a command");
        for (id, _, panel) in panel_commands() {
            assert_eq!(panel.len(), 1, "{id}");
            assert_eq!(panel_menu(id), Some(panel), "{id}");
            let spec = crate::commands::find(id).map(|c| (c.menu, c.shortcut));
            let shell = crate::shell_commands::SHELL_COMMANDS.iter().find(|c| c.0 == id).map(|c| (c.2, c.3));
            assert_eq!(spec.or(shell), Some((&[][..], None)), "{id}");
        }
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n);
        assert_eq!(panel_menu("history.stepBackward"), Some(&["History"][..]));
        assert_eq!(panel_menu("timeline.info"), None, "a query");
        assert_eq!(panel_menu("edit.copy"), None, "in a menu");
    }

    /// Every frame command of the timeline can be bound and found.
    #[test]
    fn the_timeline_commands_are_panel_commands() {
        for id in ["playPause", "nextFrame", "previousFrame", "firstFrame", "lastFrame", "setFrame", "setWorkAreaStart", "setWorkAreaEnd", "create", "delete"] {
            assert_eq!(panel_menu(&format!("timeline.{id}")), Some(&["Timeline"][..]), "{id}");
        }
    }
}

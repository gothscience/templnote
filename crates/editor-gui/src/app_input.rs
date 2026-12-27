//! Input handling: keyboard dispatch (modal layers, command
//! shortcuts, editor keys), mouse press/drag, and the switcher /
//! slash-menu modal logic.
use super::*;
use crate::app_fields::{feed_field_key, field_ctrl_chord, field_ime_commit};
use crate::app_views::{TURN_INTO_KINDS, build_block_menu_items, center_window_start};

/// Moves by `delta` enabled items without wrapping (PageUp/
/// PageDown semantics: stops at the first/last enabled row).
fn menu_move_by(items: &[BlockMenuItem], current: usize, delta: i32) -> usize {
    let n = items.len();
    if n == 0 {
        return 0;
    }
    let down = delta > 0;
    let mut idx = current.min(n - 1);
    for _ in 0..delta.unsigned_abs() {
        let mut probe = idx;
        let mut found = None;
        for _ in 0..n {
            probe = if down {
                if probe + 1 >= n {
                    break;
                }
                probe + 1
            } else {
                if probe == 0 {
                    break;
                }
                probe - 1
            };
            if !items[probe].disabled {
                found = Some(probe);
                break;
            }
        }
        match found {
            Some(p) => idx = p,
            None => break,
        }
    }
    idx
}

fn menu_move_selection(items: &[BlockMenuItem], current: usize, down: bool) -> usize {
    let n = items.len();
    if n == 0 {
        return 0;
    }
    let mut idx = current;
    for _ in 0..n {
        idx = if down {
            (idx + 1) % n
        } else {
            (idx + n - 1) % n
        };
        if !items[idx].disabled {
            return idx;
        }
    }
    current
}

impl App {
    pub(crate) fn primary_block_action(&mut self) {
        let path = self.doc.cursor();
        let Some(block) = self.doc.block_at_cursor_path(&path) else {
            return;
        };
        let (kind, attachment_id) = (block.kind, block.attachment_id.clone());
        match kind {
            BlockKind::Todo => {
                self.doc.toggle_checked(&path);
            }
            BlockKind::Audio => {
                if let Some(id) = attachment_id {
                    self.toggle_audio(&id);
                }
            }
            BlockKind::Video => {
                if let Some(id) = attachment_id {
                    self.toggle_video(&id);
                }
            }
            BlockKind::File => {
                if let Some(id) = attachment_id {
                    self.open_attachment_externally(&id);
                }
            }
            BlockKind::Image => {
                let len = self
                    .doc
                    .block_at_cursor_path(&path)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                self.doc.place_cursor(
                    Cursor {
                        block_index: path.block_index,
                        byte_offset: len,
                        column: path.column,
                    },
                    false,
                );
            }
            _ => self.doc.press_enter(),
        }
    }

    /// Starts the two-way close animations: popups fade/rise back
    /// out and are removed once their springs settle.
    pub(crate) fn close_switcher(&mut self) {
        if let Some(sw) = &mut self.switcher {
            sw.closing = true;
            sw.alpha_spring.retarget(0.0);
            sw.y_spring.retarget(10.0);
        }
    }

    pub(crate) fn close_slash_menu(&mut self) {
        if let Some(state) = &mut self.slash_menu {
            state.closing = true;
            state.alpha_spring.retarget(0.0);
            state.y_spring.retarget(10.0);
        }
    }

    pub(crate) fn close_emoji_picker(&mut self) {
        if let Some(picker) = &mut self.emoji_picker {
            picker.closing = true;
            picker.alpha_spring.retarget(0.0);
            picker.y_spring.retarget(10.0);
        }
    }

    pub(crate) fn close_font_dropdown(&mut self) {
        if let Some(dd) = &mut self.font_dropdown {
            dd.closing = true;
            dd.alpha_spring.retarget(0.0);
        }
    }

    pub(crate) fn close_settings(&mut self) {
        self.begin_view_transition();
        self.settings_open = false;
        if !self.home_open
            && let Some((left, right)) = self.saved_panels.take()
        {
            self.left_panel.open = left;
            self.right_panel.open = right;
        }
        if let Some(spring) = &mut self.settings_alpha_spring {
            spring.retarget(0.0);
        }
        if let Some(spring) = &mut self.settings_y_spring {
            spring.retarget(10.0);
        }
        self.close_font_dropdown();
    }

    pub(crate) fn close_block_menu(&mut self) {
        if let Some(menu) = &mut self.block_menu {
            menu.closing = true;
            menu.alpha_spring.retarget(0.0);
            menu.y_spring.retarget(10.0);
            menu.sub_alpha_spring.retarget(0.0);
        }
    }

    pub(crate) fn open_block_menu(&mut self, path: Cursor) {
        if self.doc.block_at_cursor_path(&path).is_none() {
            return;
        }
        self.close_switcher();
        self.close_slash_menu();
        self.close_emoji_picker();
        self.close_font_dropdown();
        let items = build_block_menu_items(&self.doc, &path, &self.source_blocks);
        if let Some(menu) = &mut self.block_menu
            && menu.block_path == path
            && menu.closing
        {
            // Reopening mid-close: reverse the springs in place.
            menu.closing = false;
            menu.alpha_spring.retarget(1.0);
            menu.y_spring.retarget(0.0);
            menu.items = items;
            return;
        }
        let selected = items.iter().position(|i| !i.disabled).unwrap_or(0);
        self.block_menu = Some(BlockMenuState {
            block_path: path,
            items,
            selected,
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            sel_spring: Spring::sel(selected as f32),
            sub_open: false,
            sub_items: Vec::new(),
            sub_selected: 0,
            sub_alpha_spring: Spring::new(0.0, 0.0, 350.0, 37.0),
            sub_sel_spring: Spring::sel(0.0),
            hover_anims: HashMap::new(),
            sub_hover_anims: HashMap::new(),
            closing: false,
        });
    }

    fn open_block_submenu(&mut self, parent: BlockMenuAction) {
        let Some(menu) = &self.block_menu else {
            return;
        };
        let path = menu.block_path;
        let Some(block) = self.doc.block_at_cursor_path(&path).cloned() else {
            return;
        };
        // Uniform span color/highlight across the block (None =
        // mixed/empty, checked against the Default row only when
        // every span agrees on None).
        let uniform = |highlight: bool| -> Option<Option<editor_core::NamedColor>> {
            let mut spans = block.all_spans().into_iter();
            let first = match spans.next() {
                Some(s) => {
                    if highlight {
                        s.highlight
                    } else {
                        s.color
                    }
                }
                None => return Some(None),
            };
            let get = |s: &editor_core::InlineSpan| {
                if highlight { s.highlight } else { s.color }
            };
            if spans.all(|s| get(s) == first) {
                Some(first)
            } else {
                None
            }
        };
        let (items, sel) = match parent {
            BlockMenuAction::TurnIntoParent => {
                let items: Vec<SubmenuItem> = TURN_INTO_KINDS
                    .iter()
                    .filter(|(kind, _)| *kind != BlockKind::Columns || path.column.is_none())
                    .map(|(kind, label)| SubmenuItem {
                        label: (*label).to_string(),
                        checked: *kind == block.kind,
                        action: SubmenuAction::TurnInto(*kind),
                    })
                    .collect();
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            BlockMenuAction::AlignParent => {
                let items: Vec<SubmenuItem> = [
                    editor_core::BlockAlign::Left,
                    editor_core::BlockAlign::Center,
                    editor_core::BlockAlign::Right,
                    editor_core::BlockAlign::Justify,
                ]
                .iter()
                .map(|a| SubmenuItem {
                    label: a.display_name().to_string(),
                    checked: *a == block.align,
                    action: SubmenuAction::Align(*a),
                })
                .collect();
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            BlockMenuAction::TextColorParent => {
                let current = uniform(false);
                let mut items = vec![SubmenuItem {
                    label: "Default".to_string(),
                    checked: current == Some(None),
                    action: SubmenuAction::TextColor(None),
                }];
                for c in editor_core::NamedColor::ALL {
                    items.push(SubmenuItem {
                        label: format!("{:?}", c),
                        checked: current == Some(Some(c)),
                        action: SubmenuAction::TextColor(Some(c)),
                    });
                }
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            BlockMenuAction::HighlightParent => {
                let current = uniform(true);
                let mut items = vec![SubmenuItem {
                    label: "None".to_string(),
                    checked: current == Some(None),
                    action: SubmenuAction::Highlight(None),
                }];
                for c in editor_core::NamedColor::ALL {
                    items.push(SubmenuItem {
                        label: format!("{:?}", c),
                        checked: current == Some(Some(c)),
                        action: SubmenuAction::Highlight(Some(c)),
                    });
                }
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            BlockMenuAction::FontParent => {
                let families = self
                    .renderer
                    .as_mut()
                    .map(|r| r.available_font_families())
                    .unwrap_or_default();
                let mut items = vec![SubmenuItem {
                    label: "Default".to_string(),
                    checked: block.font.is_none(),
                    action: SubmenuAction::Font(None),
                }];
                for fam in families {
                    let checked = block.font.as_deref() == Some(fam.as_str());
                    items.push(SubmenuItem {
                        label: fam.clone(),
                        checked,
                        action: SubmenuAction::Font(Some(fam)),
                    });
                }
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            BlockMenuAction::ColumnParent => {
                let mut items: Vec<SubmenuItem> = Vec::new();
                if let Some((top, col)) = path.column {
                    let count = self
                        .doc
                        .blocks()
                        .get(top)
                        .and_then(|b| b.columns.as_ref())
                        .map(|c| c.len())
                        .unwrap_or(0);
                    for c in 0..count {
                        items.push(SubmenuItem {
                            label: format!("Column {}", c + 1),
                            checked: c == col,
                            action: SubmenuAction::MoveToColumn(c),
                        });
                    }
                    for n in 2..=5usize {
                        items.push(SubmenuItem {
                            label: format!("Columns · {n}"),
                            checked: n == count,
                            action: SubmenuAction::SetColumnCount(n),
                        });
                    }
                    items.push(SubmenuItem {
                        label: "Add column left".to_string(),
                        checked: false,
                        action: SubmenuAction::AddColumnLeft,
                    });
                    items.push(SubmenuItem {
                        label: "Add column right".to_string(),
                        checked: false,
                        action: SubmenuAction::AddColumnRight,
                    });
                    items.push(SubmenuItem {
                        label: "Remove column".to_string(),
                        checked: false,
                        action: SubmenuAction::RemoveColumn,
                    });
                    items.push(SubmenuItem {
                        label: "Ungroup columns".to_string(),
                        checked: false,
                        action: SubmenuAction::UngroupColumns,
                    });
                } else if block.kind == BlockKind::Columns {
                    let count = block.columns.as_ref().map(|c| c.len()).unwrap_or(0);
                    for n in 2..=5usize {
                        items.push(SubmenuItem {
                            label: format!("Columns · {n}"),
                            checked: n == count,
                            action: SubmenuAction::SetColumnCount(n),
                        });
                    }
                    items.push(SubmenuItem {
                        label: "Ungroup columns".to_string(),
                        checked: false,
                        action: SubmenuAction::UngroupColumns,
                    });
                } else {
                    items.push(SubmenuItem {
                        label: "Add column left".to_string(),
                        checked: false,
                        action: SubmenuAction::AddColumnLeft,
                    });
                    items.push(SubmenuItem {
                        label: "Add column right".to_string(),
                        checked: false,
                        action: SubmenuAction::AddColumnRight,
                    });
                }
                let sel = items.iter().position(|i| i.checked).unwrap_or(0);
                (items, sel)
            }
            _ => return,
        };
        if let Some(menu) = &mut self.block_menu {
            menu.sub_items = items;
            menu.sub_open = true;
            menu.sub_alpha_spring.retarget(1.0);
            menu.sub_selected = sel;
            menu.sub_sel_spring = Spring::sel(sel as f32);
        }
    }

    fn close_block_submenu(&mut self) {
        if let Some(menu) = &mut self.block_menu {
            menu.sub_open = false;
            menu.sub_alpha_spring.retarget(0.0);
        }
    }

    fn activate_block_menu_item(&mut self, i: usize) {
        let Some((action, path, disabled)) = self.block_menu.as_ref().and_then(|m| {
            m.items
                .get(i)
                .map(|item| (item.action, m.block_path, item.disabled))
        }) else {
            return;
        };
        if disabled {
            return;
        }
        match action {
            BlockMenuAction::TurnIntoParent
            | BlockMenuAction::AlignParent
            | BlockMenuAction::TextColorParent
            | BlockMenuAction::HighlightParent
            | BlockMenuAction::FontParent
            | BlockMenuAction::ColumnParent => self.open_block_submenu(action),
            _ => {
                self.execute_block_menu_action(action, &path);
                self.close_block_menu();
            }
        }
    }

    fn activate_block_submenu_item(&mut self, i: usize) {
        let Some(action) = self
            .block_menu
            .as_ref()
            .and_then(|m| m.sub_items.get(i).map(|item| item.action.clone()))
        else {
            return;
        };
        let Some(path) = self.block_menu.as_ref().map(|m| m.block_path) else {
            return;
        };
        // Format submenus apply to the whole multi-block
        // selection when the menu block belongs to one.
        let multi = self.doc.has_block_selection()
            && self.doc.selected_block_count() > 1
            && self.doc.is_block_selected(&path);
        match action {
            SubmenuAction::TurnInto(kind) => {
                if multi {
                    self.doc.set_selected_blocks_kind(kind);
                } else {
                    self.doc.set_block_kind_at(&path, kind);
                }
            }
            SubmenuAction::Align(align) => {
                if multi {
                    self.doc.set_selected_blocks_align(align);
                } else {
                    self.doc.set_block_align_at(&path, align);
                }
            }
            SubmenuAction::TextColor(color) => {
                if multi {
                    self.doc.set_selected_blocks_text_color(color);
                } else {
                    self.doc.set_block_text_color(&path, color);
                }
            }
            SubmenuAction::Highlight(color) => {
                if multi {
                    self.doc.set_selected_blocks_highlight(color);
                } else {
                    self.doc.set_block_highlight(&path, color);
                }
            }
            SubmenuAction::Font(font) => {
                if multi {
                    self.doc.set_selected_blocks_font(font);
                } else {
                    self.doc.set_block_font_at(&path, font);
                }
            }
            SubmenuAction::MoveToColumn(col) => {
                self.doc.move_block_to_column(&path, col);
            }
            SubmenuAction::SetColumnCount(n) => {
                self.doc.set_column_count(&path, n);
            }
            SubmenuAction::AddColumnLeft => {
                self.doc.add_column_at(&path, -1);
            }
            SubmenuAction::AddColumnRight => {
                self.doc.add_column_at(&path, 1);
            }
            SubmenuAction::RemoveColumn => {
                self.doc.remove_column(&path);
            }
            SubmenuAction::UngroupColumns => {
                self.doc.ungroup_columns(&path);
            }
        }
        self.refresh_media_cache();
        self.close_block_menu();
    }

    fn execute_block_menu_action(&mut self, action: BlockMenuAction, path: &Cursor) {
        // Bulk branch: the menu was opened on a block inside a
        // multi-block selection, so group actions apply to the
        // whole selection (one undo step each, via the core).
        let multi = self.doc.has_block_selection()
            && self.doc.selected_block_count() > 1
            && self.doc.is_block_selected(path);
        if multi
            && matches!(
                action,
                BlockMenuAction::Duplicate
                    | BlockMenuAction::Delete
                    | BlockMenuAction::MoveUp
                    | BlockMenuAction::MoveDown
                    | BlockMenuAction::CopyMarkdown
            )
        {
            match action {
                BlockMenuAction::Duplicate => {
                    self.doc.duplicate_selected_blocks();
                }
                BlockMenuAction::Delete => {
                    self.doc.delete_selected_blocks();
                }
                BlockMenuAction::MoveUp => {
                    if let Some((start, _)) = self.doc.selected_block_run(path)
                        && start > 0
                    {
                        let to = Cursor {
                            block_index: start - 1,
                            byte_offset: 0,
                            column: path.column,
                        };
                        self.doc.move_selected_blocks_to(path, &to);
                    }
                }
                BlockMenuAction::MoveDown => {
                    if let Some((_, end)) = self.doc.selected_block_run(path)
                        && end > 0
                    {
                        let last = Cursor {
                            block_index: end - 1,
                            byte_offset: 0,
                            column: path.column,
                        };
                        let to = Cursor {
                            block_index: self.doc.block_subtree_end(&last) + 1,
                            byte_offset: 0,
                            column: path.column,
                        };
                        self.doc.move_selected_blocks_to(path, &to);
                    }
                }
                BlockMenuAction::CopyMarkdown => {
                    let text = self.doc.selected_blocks_markdown();
                    self.block_clipboard = Some(self.doc.selected_block_clones());
                    self.internal_clipboard = text.clone();
                    if let Some(clipboard) = &mut self.clipboard {
                        let _ = clipboard.set_text(text);
                    }
                }
                _ => {}
            }
            self.refresh_media_cache();
            return;
        }
        match action {
            BlockMenuAction::Duplicate => {
                self.doc.duplicate_at(path);
            }
            BlockMenuAction::Delete => {
                self.doc.delete_at(path);
            }
            BlockMenuAction::MoveUp => {
                if path.block_index > 0 {
                    let to = Cursor {
                        block_index: path.block_index - 1,
                        byte_offset: 0,
                        column: path.column,
                    };
                    self.doc.move_block_to(path, &to);
                }
            }
            BlockMenuAction::MoveDown => {
                let end = self.doc.block_subtree_end(path);
                let to = Cursor {
                    block_index: end + 1,
                    byte_offset: 0,
                    column: path.column,
                };
                self.doc.move_block_to(path, &to);
            }
            BlockMenuAction::CopyMarkdown => {
                if let Some(block) = self.doc.block_at_cursor_path(path).cloned() {
                    let text = editor_core::block_to_markdown(&block);
                    self.block_clipboard = Some(vec![block]);
                    self.internal_clipboard = text.clone();
                    if let Some(clipboard) = &mut self.clipboard {
                        let _ = clipboard.set_text(text);
                    }
                }
            }
            BlockMenuAction::SelectBlock => self.doc.select_block_at(path),
            BlockMenuAction::ToggleDone => {
                self.doc.toggle_checked(path);
            }
            BlockMenuAction::ToggleCollapse => {
                self.doc.toggle_collapsed(path);
            }
            BlockMenuAction::ToggleSourcePreview => {
                if let Some(block) = self.doc.block_at_cursor_path(path) {
                    let id = block.id.clone();
                    if !self.source_blocks.remove(&id) {
                        self.source_blocks.insert(id);
                    }
                }
            }
            BlockMenuAction::TurnIntoParent
            | BlockMenuAction::AlignParent
            | BlockMenuAction::TextColorParent
            | BlockMenuAction::HighlightParent
            | BlockMenuAction::FontParent
            | BlockMenuAction::ColumnParent => {}
        }
        self.refresh_media_cache();
    }

    pub(crate) fn handle_block_menu_key(&mut self, logical_key: Key) {
        if self.block_menu.as_ref().is_some_and(|m| m.closing) {
            return;
        }
        let sub_open = self.block_menu.as_ref().is_some_and(|m| m.sub_open);
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                if sub_open {
                    self.close_block_submenu();
                } else {
                    self.close_block_menu();
                }
            }
            Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::ArrowUp) => {
                let down = matches!(logical_key, Key::Named(NamedKey::ArrowDown));
                if sub_open {
                    if let Some(menu) = &mut self.block_menu {
                        let n = menu.sub_items.len();
                        menu.sub_selected = if down {
                            (menu.sub_selected + 1) % n
                        } else {
                            (menu.sub_selected + n - 1) % n
                        };
                    }
                } else if let Some(menu) = &mut self.block_menu {
                    menu.selected = menu_move_selection(&menu.items, menu.selected, down);
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if !sub_open
                    && let Some(action) = self.block_menu.as_ref().and_then(|m| {
                        m.items
                            .get(m.selected)
                            .filter(|i| {
                                matches!(
                                    i.action,
                                    BlockMenuAction::TurnIntoParent
                                        | BlockMenuAction::AlignParent
                                        | BlockMenuAction::TextColorParent
                                        | BlockMenuAction::HighlightParent
                                        | BlockMenuAction::FontParent
                                        | BlockMenuAction::ColumnParent
                                )
                            })
                            .map(|i| i.action)
                    })
                {
                    self.open_block_submenu(action);
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if sub_open {
                    self.close_block_submenu();
                }
            }
            Key::Named(NamedKey::Home) => {
                if sub_open {
                    if let Some(menu) = &mut self.block_menu {
                        menu.sub_selected = 0;
                    }
                } else if let Some(menu) = &mut self.block_menu
                    && let Some(first) = menu.items.iter().position(|i| !i.disabled)
                {
                    menu.selected = first;
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if sub_open {
                    if let Some(menu) = &mut self.block_menu {
                        menu.sub_selected = menu.sub_selected.saturating_sub(5);
                    }
                } else if let Some(menu) = &mut self.block_menu {
                    menu.selected = menu_move_by(&menu.items, menu.selected, -5);
                }
            }
            Key::Named(NamedKey::End) => {
                if sub_open {
                    if let Some(menu) = &mut self.block_menu {
                        menu.sub_selected = menu.sub_items.len().saturating_sub(1);
                    }
                } else if let Some(menu) = &mut self.block_menu
                    && let Some(last) = menu.items.iter().rposition(|i| !i.disabled)
                {
                    menu.selected = last;
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if sub_open {
                    if let Some(menu) = &mut self.block_menu {
                        menu.sub_selected =
                            (menu.sub_selected + 5).min(menu.sub_items.len().saturating_sub(1));
                    }
                } else if let Some(menu) = &mut self.block_menu {
                    menu.selected = menu_move_by(&menu.items, menu.selected, 5);
                }
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                if sub_open {
                    let sel = self
                        .block_menu
                        .as_ref()
                        .map(|m| m.sub_selected)
                        .unwrap_or(0);
                    self.activate_block_submenu_item(sel);
                } else {
                    let sel = self.block_menu.as_ref().map(|m| m.selected).unwrap_or(0);
                    self.activate_block_menu_item(sel);
                }
            }
            _ => {}
        }
    }

    /// (Re)starts a block's FLIP glide spring from `start`,
    /// preserving any in-flight velocity.
    pub(crate) fn glide_spring_insert(&mut self, id: String, start: f32) {
        let vel = self.block_glides.get(&id).map_or(0.0, |sp| sp.velocity);
        let mut sp = Spring::new(start, 0.0, 500.0, 38.0);
        sp.velocity = vel;
        self.block_glides.insert(id, sp);
    }

    /// Tracks gutter hover (anywhere on a block) and publishes
    /// this frame's icon fades + glide offsets to the renderer.
    /// Returns true when the hovered block changed.
    pub(crate) fn update_gutter_hover(&mut self) -> bool {
        let hovered = if self.gutter_drag.is_some()
            || self.tree_drag.is_some()
            || self.marquee_drag.is_some()
            || self.settings_open
            || self.block_menu.is_some()
            || !self.pointer_inside
        {
            None
        } else {
            let (lx, ly) = self.logical_mouse_pos();
            self.renderer
                .as_ref()
                .and_then(|r| r.block_at_point(lx, ly))
        };
        let mut changed = false;
        if self.row_props.is_some() && !self.settings_open && self.pointer_inside {
            let (lx, ly) = self.logical_mouse_pos();
            let hit = self
                .renderer
                .as_ref()
                .and_then(|r| r.row_prop_hit_at_point(lx, ly));
            let new_hr = match hit {
                Some(RowPropHit::Value(i)) => Some(i),
                _ => None,
            };
            if let Some(rp) = &mut self.row_props
                && rp.hover_row != new_hr
            {
                rp.hover_row = new_hr;
                changed = true;
            }
        }
        if self.database.is_some() && !self.settings_open && self.pointer_inside {
            let (lx, ly) = self.logical_mouse_pos();
            let hit = self
                .renderer
                .as_ref()
                .and_then(|r| r.db_hit_at_point(lx, ly))
                .map(|(h, _, _, _, _)| h);
            if let Some(db) = &mut self.database {
                let mut touched = false;
                for key in [
                    DbHit::ViewPill,
                    DbHit::ViewSettings,
                    DbHit::NewRow,
                    DbHit::NewMenu,
                    DbHit::AddProperty,
                    DbHit::NewPageRow,
                ] {
                    let target = if hit == Some(key) { 1.0 } else { 0.0 };
                    if target > 0.5 || db.hover_anims.contains_key(&key) {
                        let sp = db.hover_anims.entry(key).or_insert_with(Spring::hover);
                        if (sp.target - target).abs() > 0.01 {
                            sp.retarget(target);
                            touched = true;
                        }
                    }
                }
                let new_row = match hit {
                    Some(DbHit::Cell(r, _)) | Some(DbHit::OpenRow(r)) => Some(r),
                    _ => None,
                };
                if new_row != db.hovered_row {
                    db.hovered_row = new_row;
                    touched = true;
                }
                if let Some(r) = new_row {
                    let target = if hit == Some(DbHit::OpenRow(r)) {
                        1.0
                    } else {
                        0.0
                    };
                    let key = DbHit::OpenRow(r);
                    if target > 0.5 || db.hover_anims.contains_key(&key) {
                        let sp = db.hover_anims.entry(key).or_insert_with(Spring::hover);
                        if (sp.target - target).abs() > 0.01 {
                            sp.retarget(target);
                            touched = true;
                        }
                    }
                }
                let new_col = match hit {
                    Some(DbHit::ColumnHeader(c)) => Some(c),
                    _ => None,
                };
                if new_col != db.hovered_col_header {
                    db.hovered_col_header = new_col;
                    touched = true;
                }
                if let Some(pop) = &mut db.popover {
                    let new_ph = match hit {
                        Some(DbHit::PopoverKind(i))
                        | Some(DbHit::PopoverNewAction(i))
                        | Some(DbHit::PopoverColAction(i)) => Some(i),
                        Some(DbHit::PopoverViewSwitch(vk)) => Some(match vk {
                            templnote_storage::DatabaseViewKind::Table => 0,
                            templnote_storage::DatabaseViewKind::Board => 1,
                            templnote_storage::DatabaseViewKind::Calendar => 2,
                        }),
                        _ => None,
                    };
                    if new_ph != pop.hover_idx {
                        pop.hover_idx = new_ph;
                        touched = true;
                    }
                    let new_hh = match hit {
                        Some(h @ DbHit::DateToday)
                        | Some(h @ DbHit::DatePrevMonth)
                        | Some(h @ DbHit::DateNextMonth)
                        | Some(h @ DbHit::DateDay(_, _, _))
                        | Some(h @ DbHit::DateClear) => Some(h),
                        _ => None,
                    };
                    if new_hh != pop.hover_hit {
                        pop.hover_hit = new_hh;
                        touched = true;
                    }
                }
                if touched {
                    changed = true;
                }
            }
        }
        if hovered != self.hover_gutter_block {
            changed = true;
            if let Some(old) = self.hover_gutter_block
                && let Some(sp) = self.gutter_hover_anims.get_mut(&old)
            {
                // Snappier fade-out so a trail of dying icons does
                // not linger while crossing blocks.
                sp.stiffness = 650.0;
                sp.damping = 42.0;
                sp.retarget(0.0);
            }
            self.hover_gutter_block = hovered;
            if let Some(idx) = hovered {
                let sp = self
                    .gutter_hover_anims
                    .entry(idx)
                    .or_insert_with(Spring::hover);
                sp.stiffness = 300.0;
                sp.damping = 30.0;
                sp.retarget(1.0);
            }
        }
        // Edge autoscroll while dragging: holding the pointer near
        // the viewport top/bottom edges scrolls the document (and
        // the drag target keeps tracking on following frames).
        let drag_active = self.gutter_drag.as_ref().is_some_and(|d| d.dragging)
            || self.marquee_drag.as_ref().is_some_and(|d| d.dragging);
        if drag_active && self.pointer_inside {
            let (_, ly) = self.logical_mouse_pos();
            if let Some(renderer) = &mut self.renderer {
                let top_edge = renderer::TOOLBAR_H + 8.0;
                let bottom_edge = renderer.logical_height() - renderer::STATUS_H - 8.0;
                if ly < top_edge + 40.0 {
                    renderer.scroll_by(-((top_edge + 40.0 - ly) * 3.0).min(360.0));
                } else if ly > bottom_edge - 40.0 {
                    renderer.scroll_by(((ly - (bottom_edge - 40.0)) * 3.0).min(360.0));
                }
            }
            // A marquee's endpoint block moves with the scroll
            // even without new motion events: recompute it.
            if self.marquee_drag.as_ref().is_some_and(|d| d.dragging) {
                let (lx, ly) = self.logical_mouse_pos();
                self.handle_marquee_motion(lx, ly);
            }
        }
        let alphas: Vec<(renderer::BlockPath, f32)> = self
            .gutter_hover_anims
            .iter()
            .filter(|(_, sp)| sp.value > 0.001)
            .map(|(i, sp)| (*i, sp.value.clamp(0.0, 1.0)))
            .collect();
        // Selected blocks keep their gutter handles visible (no
        // hover spring needed) so the group reads at a glance.
        let mut alphas = alphas;
        if self.doc.has_block_selection() {
            let shown: std::collections::HashSet<renderer::BlockPath> =
                alphas.iter().map(|(p, _)| *p).collect();
            for path in self.doc.selected_block_paths() {
                let rp = renderer::path_from_cursor(&path);
                if !shown.contains(&rp) {
                    alphas.push((rp, 0.9));
                }
            }
        }
        let mut offsets: Vec<(String, f32)> = self
            .block_glides
            .iter()
            .filter(|(_, sp)| sp.value.abs() > 0.05)
            .map(|(id, sp)| (id.clone(), sp.value))
            .collect();
        // The dragged block floats on its spring instead of gliding
        // slot-to-slot. Tree file drags feed the same GPU ghost.
        let gutter_dragging = self.gutter_drag.as_ref().is_some_and(|d| d.dragging);
        let tree_dragging = self.tree_drag.as_ref().is_some_and(|d| d.dragging);
        if let Some(float) = &self.drag_float
            && (gutter_dragging || tree_dragging)
        {
            let float_top = float.value;
            if self.renderer.as_ref().is_some_and(|r| r.drag_active()) {
                // GPU drag layer: the captured texture quad follows
                // the float springs; no layout offset needed.
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_drag_top(float_top - 2.0);
                    renderer.set_drag_x_offset(self.drag_float_x.as_ref().map_or(0.0, |f| f.value));
                }
            } else if let Some(drag) = &self.gutter_drag {
                let dragged_id = self
                    .doc
                    .block_at_cursor_path(&drag.block_path)
                    .map(|b| b.id.clone());
                let top = self
                    .renderer
                    .as_ref()
                    .and_then(|r| {
                        r.frame_block_geometry(&renderer::path_from_cursor(&drag.block_path))
                    })
                    .map(|(t, _)| t);
                if let (Some(id), Some(top)) = (dragged_id, top) {
                    offsets.retain(|(oid, _)| oid != &id);
                    let off = float_top - top;
                    if off.abs() > 0.05 {
                        offsets.push((id, off));
                    }
                }
            }
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_gutter_alphas(alphas);
            renderer.set_block_glides(offsets);
        }
        changed
    }

    /// Live column-separator resize: adjust the two adjacent
    /// column weights from the drag start snapshot (the undo
    /// step was begun at press time in `handle_mouse_press`).
    pub(crate) fn handle_column_resize_motion(&mut self, lx: f32) {
        let Some(drag) = &self.column_resize else {
            return;
        };
        let (top, boundary, start_x, start_weights) = (
            drag.top,
            drag.boundary,
            drag.start_x,
            drag.start_weights.clone(),
        );
        let avail = self
            .renderer
            .as_ref()
            .map(|r| r.column_width())
            .unwrap_or(720.0)
            .max(100.0);
        let sum: f32 = start_weights.iter().sum::<f32>().max(0.001);
        let delta = (lx - start_x) / avail * sum;
        let min_weight = 80.0 / avail * sum;
        let pair = start_weights[boundary] + start_weights[boundary + 1];
        let raw_left = start_weights[boundary] + delta;
        let at_limit = raw_left < min_weight || raw_left > pair - min_weight;
        let weights =
            editor_core::Document::resized_weights(&start_weights, boundary, delta, min_weight);
        self.doc.set_column_weights(top, weights);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_resize_at_limit(at_limit);
        }
    }

    /// Gutter drag motion: past a small threshold the dragged
    /// block floats on a spring following the pointer. The
    /// document is NOT mutated during the drag (columns make
    /// live reordering messy); the drop applies once on release
    /// via `drag_target_at_point`.
    pub(crate) fn handle_gutter_motion(&mut self, lx: f32, ly: f32) {
        let Some((path, started, start_x, start_y)) = self
            .gutter_drag
            .as_ref()
            .map(|d| (d.block_path, d.dragging, d.start_x, d.start_y))
        else {
            return;
        };
        if !started {
            if (lx - start_x).abs() < 4.0 && (ly - start_y).abs() < 4.0 {
                return;
            }
            let top = self
                .renderer
                .as_ref()
                .and_then(|r| r.frame_block_geometry(&renderer::path_from_cursor(&path)))
                .map(|(t, _)| t)
                .unwrap_or(ly);
            if let Some(drag) = &mut self.gutter_drag {
                drag.dragging = true;
                drag.grab_offset = ly - top;
            }
            self.drag_float = Some(Spring::new(top, top, 650.0, 40.0));
            self.drag_float_x = Some(Spring::new(0.0, 0.0, 650.0, 40.0));
            if let Some(renderer) = &mut self.renderer {
                renderer.begin_drag_capture(renderer::path_from_cursor(&path));
                renderer.set_drag_gutter(Some(renderer::path_from_cursor(&path)));
                let origin_x = renderer.drag_capture_rect().0;
                if let Some(drag) = &mut self.gutter_drag {
                    drag.grab_offset_x = start_x - origin_x;
                }
            }
            self.close_block_menu();
            self.hover_gutter_block = None;
        }
        let grab = self
            .gutter_drag
            .as_ref()
            .map(|d| d.grab_offset)
            .unwrap_or(0.0);
        if let Some(f) = &mut self.drag_float {
            f.retarget(ly - grab);
        }
        // Live drop preview + horizontal float follow.
        let grab_x = self
            .gutter_drag
            .as_ref()
            .map(|d| d.grab_offset_x)
            .unwrap_or(0.0);
        let win_w = self.logical_window_width();
        if let Some(renderer) = &mut self.renderer {
            let preview = renderer.drag_target_at_point(lx, ly).map(|t| match t {
                renderer::DragTarget::Before(p) => {
                    renderer::DragPreview::Before(renderer::path_from_cursor(&p))
                }
                renderer::DragTarget::NewColumn { target, side } => {
                    renderer::DragPreview::NewColumn(renderer::path_from_cursor(&target), side)
                }
            });
            renderer.set_drag_preview(preview);
            let (cap_x, _, cap_w, _) = renderer.drag_capture_rect();
            let desired = (lx - grab_x - cap_x).clamp(-cap_x, (win_w - cap_x - cap_w).max(-cap_x));
            if let Some(f) = &mut self.drag_float_x {
                f.retarget(desired);
            }
        }
    }

    /// Gutter press released: a plain click opens the context menu;
    /// a completed drag applies the drop target under the pointer
    /// (move within/across columns, or pair into a new column).
    pub(crate) fn handle_gutter_release(&mut self) {
        let Some(drag) = self.gutter_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.set_drag_gutter(None);
            renderer.set_drag_preview(None);
            renderer.set_drag_x_offset(0.0);
        }
        self.drag_float_x = None;
        if drag.dragging {
            // Glide the dragged block from its float offset into
            // its (possibly new) slot.
            if let (Some(float), Some(block)) = (
                &self.drag_float,
                self.doc.block_at_cursor_path(&drag.block_path),
            ) {
                let id = block.id.clone();
                if let Some((top, _)) = self.renderer.as_ref().and_then(|r| {
                    r.frame_block_geometry(&renderer::path_from_cursor(&drag.block_path))
                }) {
                    let off = float.value - top;
                    if off.abs() > 0.5 {
                        self.glide_spring_insert(id, off);
                    }
                }
            }
            self.drag_float = None;
            if let Some(renderer) = &mut self.renderer {
                renderer.end_drag_capture();
            }
            let (lx, ly) = self.logical_mouse_pos();
            if let Some(target) = self
                .renderer
                .as_ref()
                .and_then(|r| r.drag_target_at_point(lx, ly))
            {
                // Dragging a block that belongs to a multi-block
                // selection moves its contiguous selected run as
                // one segment; pairing into a new column stays a
                // single-block operation (the group inserts
                // before the target instead).
                let group_drag = self.doc.has_block_selection()
                    && self.doc.selected_block_count() > 1
                    && self.doc.is_block_selected(&drag.block_path);
                match target {
                    renderer::DragTarget::Before(p) => {
                        if group_drag {
                            self.doc.move_selected_blocks_to(&drag.block_path, &p);
                        } else {
                            self.doc.move_block_to(&drag.block_path, &p);
                        }
                    }
                    renderer::DragTarget::NewColumn { target, side } => {
                        if group_drag {
                            self.doc.move_selected_blocks_to(&drag.block_path, &target);
                        } else {
                            self.doc.pair_columns(&drag.block_path, &target, side);
                        }
                    }
                }
            }
            self.hover_gutter_block = None;
            self.refresh_media_cache();
        } else {
            self.open_block_menu(drag.block_path);
        }
        self.request_redraw();
    }

    /// Esc during a gutter drag: the document was never mutated
    /// mid-drag, so cancelling just glides the floated block back
    /// to its slot.
    pub(crate) fn cancel_gutter_drag(&mut self) {
        let Some(drag) = self.gutter_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.end_drag_capture();
            renderer.set_drag_gutter(None);
            renderer.set_drag_preview(None);
            renderer.set_drag_x_offset(0.0);
        }
        self.drag_float_x = None;
        if drag.dragging {
            if let (Some(float), Some(block)) = (
                &self.drag_float,
                self.doc.block_at_cursor_path(&drag.block_path),
            ) {
                let id = block.id.clone();
                if let Some((top, _)) = self.renderer.as_ref().and_then(|r| {
                    r.frame_block_geometry(&renderer::path_from_cursor(&drag.block_path))
                }) {
                    let off = float.value - top;
                    if off.abs() > 0.5 {
                        self.glide_spring_insert(id, off);
                    }
                }
            }
            self.drag_float = None;
        }
        self.hover_gutter_block = None;
        self.request_redraw();
    }

    /// Marquee motion: past a small threshold the press becomes
    /// a rubber-band drag. The selection is the live
    /// reading-order range from the start block to the block
    /// nearest the pointer (reversible; Ctrl at press unions
    /// it with the pre-drag selection). The document is only
    /// mutated through selection state, never content.
    pub(crate) fn handle_marquee_motion(&mut self, lx: f32, ly: f32) {
        let Some(drag) = &self.marquee_drag else {
            return;
        };
        let (start_x, start_y, start_path, additive, base_paths, started) = (
            drag.start_x,
            drag.start_y,
            drag.start_path,
            drag.additive,
            drag.base_paths.clone(),
            drag.dragging,
        );
        if !started && (lx - start_x).abs() < 4.0 && (ly - start_y).abs() < 4.0 {
            return;
        }
        if !started {
            if let Some(d) = &mut self.marquee_drag {
                d.dragging = true;
            }
            self.close_block_menu();
        }
        let Some(current_rp) = self
            .renderer
            .as_ref()
            .and_then(|r| r.nearest_block_at_point(lx, ly))
        else {
            return;
        };
        let current = renderer::cursor_from_path(current_rp, 0);
        self.doc.select_blocks_between(&start_path, &current);
        if additive && !base_paths.is_empty() {
            let mut paths = base_paths;
            paths.extend(self.doc.selected_block_paths());
            self.doc.set_selected_blocks(&paths);
        }
        let rect = (
            start_x.min(lx),
            start_y.min(ly),
            (lx - start_x).abs(),
            (ly - start_y).abs(),
        );
        if let Some(renderer) = &mut self.renderer {
            renderer.set_marquee_rect(Some(rect));
        }
        self.request_redraw();
    }

    /// Marquee released: a completed drag keeps its selection
    /// (and becomes the Shift+click anchor); a plain click
    /// falls back to placing the caret where a margin click
    /// always did.
    pub(crate) fn handle_marquee_release(&mut self) {
        let Some(drag) = self.marquee_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.set_marquee_rect(None);
        }
        if drag.dragging {
            if self.doc.has_block_selection() {
                self.block_select_anchor = Some(drag.start_path);
            }
        } else {
            self.doc.place_cursor(drag.click_cursor, false);
            self.block_select_anchor = None;
        }
        self.request_redraw();
    }

    /// Esc during a marquee drag: restore the selection from
    /// before the drag (content was never touched).
    pub(crate) fn cancel_marquee_drag(&mut self) {
        let Some(drag) = self.marquee_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.set_marquee_rect(None);
        }
        self.doc.set_selected_blocks(&drag.base_paths);
        self.request_redraw();
    }

    /// Moves the contiguous selected run containing the first
    /// selected block one step up/down in its list (block-menu
    /// Move up/down and Alt+Shift+Arrow share this). No-op
    /// without a multi-block selection or at the list boundary.
    pub(crate) fn move_block_selection(&mut self, down: bool) {
        let Some(first) = self.doc.selected_block_paths().into_iter().next() else {
            return;
        };
        let Some((start, end)) = self.doc.selected_block_run(&first) else {
            return;
        };
        let to = if down {
            let last = Cursor {
                block_index: end - 1,
                byte_offset: 0,
                column: first.column,
            };
            Cursor {
                block_index: self.doc.block_subtree_end(&last) + 1,
                byte_offset: 0,
                column: first.column,
            }
        } else {
            if start == 0 {
                return;
            }
            Cursor {
                block_index: start - 1,
                byte_offset: 0,
                column: first.column,
            }
        };
        self.doc.move_selected_blocks_to(&first, &to);
    }

    pub(crate) fn toggle_settings(&mut self) {
        if self.settings_open {
            self.close_settings();
            return;
        }
        // Opening Settings is a modal switch: finish any open
        // field editor first (a refused db-cell commit keeps
        // Settings closed); never leave a stale editor behind.
        if !self.begin_modal_field() {
            return;
        }
        if !self.home_open && self.saved_panels.is_none() {
            self.saved_panels = Some((self.left_panel.open, self.right_panel.open));
        }
        self.left_panel.open = false;
        self.right_panel.open = false;
        self.begin_view_transition();
        self.settings_open = true;
        self.settings_pane = None;
        self.close_link_popup();
        self.close_block_menu();
        // Mutual exclusion: opening Settings closes the other
        // popups (previously the gear could open Settings
        // underneath an open search palette, with keyboard
        // routing to the palette but the page visible behind).
        self.close_switcher();
        self.close_slash_menu();
        self.close_emoji_picker();
        match &mut self.settings_alpha_spring {
            Some(spring) => spring.retarget(1.0),
            None => {
                self.settings_alpha_spring = Some(Spring::popup_in());
            }
        }
        match &mut self.settings_y_spring {
            Some(spring) => spring.retarget(0.0),
            None => {
                self.settings_y_spring = Some(Spring::popup_y());
            }
        }
    }

    pub(crate) fn open_switcher(&mut self) {
        self.close_block_menu();
        self.close_slash_menu();
        self.close_emoji_picker();
        if !self.begin_modal_field() {
            return;
        }
        self.switcher_glide.clear();
        let results = self.search_global_library("", None);
        if let Some(sw) = &mut self.switcher {
            // Reopening mid-close: reverse the springs in place.
            sw.closing = false;
            sw.alpha_spring.retarget(1.0);
            sw.y_spring.retarget(0.0);
            sw.query.clear();
            sw.sel = None;
            sw.caret = 0;
            sw.history = FieldHistory::default();
            sw.vim.reset(true);
            sw.filter = None;
            sw.results = results;
            sw.selected = 0;
            sw.start = 0;
            sw.sel_spring.retarget_sel(0.0);
            sw.version += 1;
            return;
        }
        self.switcher = Some(SwitcherState {
            query: String::new(),
            sel: None,
            caret: 0,
            history: FieldHistory::default(),
            vim: app_fields::FieldVim::new(true),
            results,
            selected: 0,
            start: 0,
            version: 1,
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            sel_spring: Spring::sel(0.0),
            hover_anims: HashMap::new(),
            closing: false,
            filter: None,
        });
    }

    pub(crate) fn refresh_switcher(&mut self) {
        let Some(mut sw) = self.switcher.take() else {
            return;
        };
        if sw.closing {
            self.switcher = Some(sw);
            return;
        }
        sw.results = self.search_global_library(&sw.query.clone(), sw.filter);
        sw.selected = 0;
        sw.start = 0;
        sw.sel_spring.retarget_sel(0.0);
        sw.version += 1;
        self.switcher = Some(sw);
    }

    fn cycle_switcher_filter(&mut self, forward: bool) {
        const ORDER: [Option<GlobalHitKind>; 6] = [
            None,
            Some(GlobalHitKind::Page),
            Some(GlobalHitKind::Block),
            Some(GlobalHitKind::DatabaseItem),
            Some(GlobalHitKind::File),
            Some(GlobalHitKind::Folder),
        ];
        if let Some(sw) = &mut self.switcher {
            let cur = ORDER.iter().position(|f| *f == sw.filter).unwrap_or(0);
            let next = if forward {
                (cur + 1) % ORDER.len()
            } else {
                (cur + ORDER.len() - 1) % ORDER.len()
            };
            sw.filter = ORDER[next];
        }
        self.refresh_switcher();
    }

    fn open_hit_page(&mut self, hit: &GlobalHit) {
        let file = PathBuf::from(&hit.file_path);
        let current = self
            .storage
            .as_ref()
            .map(|storage| storage.db_path().to_path_buf());
        if current.as_deref() != Some(file.as_path()) {
            self.open_storage_at(file);
        }
        if !hit.page_id.is_empty() {
            self.switch_to_page(&hit.page_id);
        }
    }

    /// Byte range of the first query term in a block's plain text.
    fn term_range_in_block(&self, path: &Cursor, query: &str) -> Option<(usize, usize)> {
        let text: String = self
            .doc
            .block_at_cursor_path(path)?
            .content
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        let lower = text.to_lowercase();
        for term in query.to_lowercase().split_whitespace() {
            if let Some(pos) = lower.find(term) {
                let mut start = pos;
                while start > 0 && !text.is_char_boundary(start) {
                    start -= 1;
                }
                let mut end = (pos + term.len()).min(text.len());
                while end < text.len() && !text.is_char_boundary(end) {
                    end += 1;
                }
                return Some((start, end.max(start)));
            }
        }
        None
    }

    fn term_offset_in_block(&self, path: &Cursor, query: &str) -> Option<usize> {
        self.term_range_in_block(path, query)
            .map(|(start, _)| start)
    }

    /// First (block path, range) containing any query term.
    fn find_term_block(&self, query: &str) -> Option<(Cursor, usize, usize)> {
        for path in self.doc.flat_paths() {
            let Some(block) = self.doc.block_at_cursor_path(&path) else {
                continue;
            };
            if block.kind == BlockKind::Table {
                continue;
            }
            if let Some((start, end)) = self.term_range_in_block(&path, query) {
                return Some((path, start, end));
            }
        }
        None
    }

    /// Places the caret at `start` and extends the selection to `end`.
    fn select_range(&mut self, path: &Cursor, start: usize, end: usize) {
        self.doc.place_cursor(
            Cursor {
                block_index: path.block_index,
                byte_offset: start,
                column: path.column,
            },
            false,
        );
        if end > start {
            self.doc.place_cursor(
                Cursor {
                    block_index: path.block_index,
                    byte_offset: end,
                    column: path.column,
                },
                true,
            );
        }
        self.desired_column = None;
    }

    /// Whether `path` canonicalizes inside the library directory
    /// (search-hit containment; always true without a library).
    fn path_in_library(&self, path: &std::path::Path) -> bool {
        let Some(lib) = &self.library_dir else {
            return true;
        };
        let Ok(canon_lib) = lib.canonicalize() else {
            return false;
        };
        let Ok(canon_path) = path.canonicalize() else {
            return false;
        };
        canon_path.starts_with(canon_lib)
    }

    pub(crate) fn activate_switcher_selection(&mut self) {
        let Some(hit) = self
            .switcher
            .as_ref()
            .and_then(|sw| sw.results.get(sw.selected).cloned())
        else {
            return;
        };
        let query = self
            .switcher
            .as_ref()
            .map(|sw| sw.query.clone())
            .unwrap_or_default();
        self.close_switcher();
        // Containment: index paths come from the library scan,
        // but a crafted/pre-seeded index DB could point anywhere.
        // Refuse to open (or xdg-open) paths outside the library.
        if !self.path_in_library(std::path::Path::new(&hit.file_path)) {
            eprintln!("Refusing search hit outside library: {}", hit.file_path);
            return;
        }
        match hit.kind {
            GlobalHitKind::Page | GlobalHitKind::DatabaseItem => {
                self.open_hit_page(&hit);
                if !query.trim().is_empty()
                    && self.page_id.as_deref() == Some(hit.page_id.as_str())
                    && let Some((path, start, end)) = self.find_term_block(&query)
                {
                    self.select_range(&path, start, end);
                }
            }
            GlobalHitKind::Block => {
                self.open_hit_page(&hit);
                let found = self.doc.flat_paths().into_iter().find(|p| {
                    self.doc
                        .block_at_cursor_path(p)
                        .is_some_and(|b| b.id == hit.block_id)
                });
                if let Some(path) = found {
                    // Select the exact matched occurrence (tables keep
                    // the plain caret placement below).
                    let kind = self.doc.block_at_cursor_path(&path).unwrap().kind;
                    if kind != BlockKind::Table && hit.match_end > hit.match_start {
                        self.select_range(&path, hit.match_start, hit.match_end);
                        self.request_redraw();
                        return;
                    }
                    // Land the caret on the first query term in the block.
                    let offset = self.term_offset_in_block(&path, &query).unwrap_or(0);
                    self.doc.place_cursor(
                        Cursor {
                            block_index: path.block_index,
                            byte_offset: offset,
                            column: path.column,
                        },
                        false,
                    );
                    self.desired_column = None;
                }
            }
            GlobalHitKind::File => {
                if hit.file_path.ends_with(".templ") {
                    // Open the file in-app at its first page.
                    let first_page = self
                        .index
                        .as_ref()
                        .and_then(|index| index.list_pages().ok())
                        .and_then(|pages| {
                            pages
                                .into_iter()
                                .find(|p| p.file_path == hit.file_path)
                                .map(|p| p.page_id)
                        });
                    let file = PathBuf::from(&hit.file_path);
                    let current = self
                        .storage
                        .as_ref()
                        .map(|storage| storage.db_path().to_path_buf());
                    if current.as_deref() != Some(file.as_path()) {
                        self.open_storage_at(file);
                    }
                    if let Some(page_id) = first_page {
                        self.switch_to_page(&page_id);
                    }
                } else if executable_extension_denied(Path::new(&hit.file_path)) {
                    eprintln!(
                        "Refusing to open executable-type file externally: {}",
                        hit.file_path
                    );
                } else if let Err(e) = std::process::Command::new("xdg-open")
                    .arg(&hit.file_path)
                    .spawn()
                {
                    eprintln!("Failed to open {} externally: {e}", hit.file_path);
                }
            }
            GlobalHitKind::Folder => {
                self.reveal_hit_in_explorer(&hit);
            }
        }
        self.request_redraw();
    }

    /// Ctrl+Enter in the palette: reveal the hit in the Explorer.
    pub(crate) fn reveal_switcher_selection(&mut self) {
        let Some(hit) = self
            .switcher
            .as_ref()
            .and_then(|sw| sw.results.get(sw.selected).cloned())
        else {
            return;
        };
        self.close_switcher();
        self.reveal_hit_in_explorer(&hit);
        self.request_redraw();
    }

    fn reveal_hit_in_explorer(&mut self, hit: &GlobalHit) {
        self.assign_item_to(PanelSide::Left, PanelItem::FileExplorer);
        let target: PathBuf = PathBuf::from(&hit.file_path);
        // Expand every ancestor directory (relative to the library).
        let expand_up_to: Option<PathBuf> = match hit.kind {
            GlobalHitKind::Folder => target.parent().map(|p| p.to_path_buf()),
            _ => target.parent().map(|p| p.to_path_buf()),
        };
        if let (Some(lib), Some(up_to)) = (self.library_dir.clone(), expand_up_to.clone())
            && let Ok(rel) = up_to.strip_prefix(&lib)
        {
            let mut cur = lib.clone();
            for comp in rel.components() {
                cur.push(comp.as_os_str());
                self.expanded_nodes.insert(format!("dir:{}", cur.display()));
            }
        }
        if hit.kind != GlobalHitKind::Folder {
            self.expanded_nodes
                .insert(format!("file:{}", target.display()));
        }
        self.rebuild_library_tree();
        // Preferred node, then fallbacks that exist in the tree.
        let mut candidates: Vec<String> = Vec::new();
        match hit.kind {
            GlobalHitKind::Folder => {
                candidates.push(format!("dir:{}", target.display()));
            }
            GlobalHitKind::File => {
                candidates.push(format!("file:{}", target.display()));
                if let Some(parent) = target.parent() {
                    candidates.push(format!("dir:{}", parent.display()));
                }
            }
            _ => {
                if !hit.page_id.is_empty() {
                    candidates.push(format!("page:{}:{}", hit.file_path, hit.page_id));
                }
                candidates.push(format!("file:{}", hit.file_path));
                if let Some(parent) = target.parent() {
                    candidates.push(format!("dir:{}", parent.display()));
                }
            }
        }
        if let Some(node) = candidates
            .iter()
            .find(|c| self.tree_nodes.iter().any(|n| &n.node_id == *c))
        {
            self.selected_node = Some(node.clone());
        }
        self.ensure_selected_visible();
        self.sidebar_version += 1;
    }

    pub(crate) fn handle_switcher_key(&mut self, logical_key: Key) {
        if self.switcher.as_ref().is_some_and(|sw| sw.closing) {
            return;
        }
        let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
        // Alt+1..6 jump straight to a filter scope.
        if self.modifiers.alt_key()
            && let Key::Character(s) = &logical_key
            && let Some(filter) = match s.to_lowercase().as_str() {
                "1" => Some(None),
                "2" => Some(Some(GlobalHitKind::Page)),
                "3" => Some(Some(GlobalHitKind::Block)),
                "4" => Some(Some(GlobalHitKind::DatabaseItem)),
                "5" => Some(Some(GlobalHitKind::File)),
                "6" => Some(Some(GlobalHitKind::Folder)),
                _ => None,
            }
        {
            if let Some(sw) = &mut self.switcher {
                sw.filter = filter;
            }
            self.refresh_switcher();
            return;
        }
        if ctrl
            && matches!(
                logical_key,
                Key::Character(_)
                    | Key::Named(
                        NamedKey::Backspace
                            | NamedKey::Delete
                            | NamedKey::ArrowLeft
                            | NamedKey::ArrowRight
                    )
            )
        {
            let paste_text = if matches!(&logical_key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
            {
                single_line(&self.clipboard_text())
            } else {
                String::new()
            };
            let mut copied: Option<String> = None;
            let mut changed = false;
            if let Some(sw) = &mut self.switcher {
                changed =
                    field_ctrl_chord(sw, logical_key, self.modifiers, &paste_text, &mut copied);
            }
            if let Some(text) = copied {
                self.set_clipboard_text(&text);
            }
            if changed {
                self.refresh_switcher();
            }
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                let close = self.switcher.as_mut().is_some_and(app_fields::field_escape);
                if close {
                    self.close_switcher();
                    return;
                }
                if let Some(sw) = &mut self.switcher {
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::Enter) => {
                if ctrl {
                    self.reveal_switcher_selection();
                } else {
                    self.activate_switcher_selection();
                }
                return;
            }
            Key::Named(NamedKey::Tab) => {
                if self.modifiers.shift_key() {
                    self.cycle_switcher_filter(false);
                } else {
                    self.cycle_switcher_filter(true);
                }
                return;
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(sw) = &mut self.switcher
                    && !sw.results.is_empty()
                {
                    sw.selected = (sw.selected + 1) % sw.results.len();
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(sw) = &mut self.switcher
                    && !sw.results.is_empty()
                {
                    let len = sw.results.len();
                    sw.selected = (sw.selected + len - 1) % len;
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(sw) = &mut self.switcher
                    && !sw.results.is_empty()
                {
                    sw.selected = (sw.selected + 8).min(sw.results.len() - 1);
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(sw) = &mut self.switcher {
                    sw.selected = sw.selected.saturating_sub(8);
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(sw) = &mut self.switcher {
                    sw.selected = 0;
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(sw) = &mut self.switcher
                    && !sw.results.is_empty()
                {
                    sw.selected = sw.results.len() - 1;
                    sw.version += 1;
                }
            }
            key => {
                let mut feed = app_fields::FieldFeed::default();
                if let Some(sw) = &mut self.switcher {
                    feed = feed_field_key(sw, &key, self.modifiers);
                    if (feed.changed || feed.mode_changed) && !feed.text_changed {
                        sw.version += 1;
                    }
                }
                if feed.text_changed {
                    self.refresh_switcher();
                }
            }
        }
        if let Some(sw) = &mut self.switcher {
            sw.start = center_window_start(sw.selected, sw.results.len(), 8);
        }
    }

    pub(crate) fn can_open_slash_menu(&self) -> bool {
        if self.doc.has_selection() {
            return false;
        }
        let cursor = self.doc.cursor();
        let Some(block) = self.doc.block_at_cursor_path(&cursor) else {
            return false;
        };
        block.is_text_empty() && !matches!(block.kind, BlockKind::Code | BlockKind::Divider)
    }

    pub(crate) fn open_slash_menu(&mut self) {
        self.close_block_menu();
        let version = next_version(&mut self.slash_version_counter);
        if let Some(state) = &mut self.slash_menu {
            state.closing = false;
            state.alpha_spring.retarget(1.0);
            state.y_spring.retarget(0.0);
            state.query.clear();
            state.selected = 0;
            state.start = 0;
            state.version = version;
            return;
        }
        self.slash_menu = Some(SlashState {
            query: String::new(),
            filtered: Vec::new(),
            filtered_query: String::new(),
            selected: 0,
            start: 0,
            version,
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            sel_spring: Spring::sel(0.0),
            hover_anims: HashMap::new(),
            closing: false,
        });
    }

    pub(crate) fn activate_slash_selection(&mut self) {
        if let Some(state) = &mut self.slash_menu {
            refresh_slash_filter(state, self.doc.cursor().column.is_some());
        }
        let Some(action) = self.slash_menu.as_ref().and_then(|state| {
            state
                .filtered
                .get(state.selected)
                .map(|&i| SLASH_COMMANDS[i].action)
        }) else {
            return;
        };
        self.close_slash_menu();
        match action {
            SlashAction::Block(kind) => {
                self.doc.execute_slash_command(kind);
            }
            SlashAction::Callout(variant) => {
                if self.doc.execute_slash_command(BlockKind::Callout) {
                    let path = self.doc.cursor();
                    self.doc.set_callout_kind(&path, variant);
                }
            }
            SlashAction::Media(kind) => {
                if let Some(path) = pick_file_dialog("Insert Media", None)
                    && let Some((_file_kind, attachment_id)) = self.ingest_media_path(&path)
                    && self.doc.execute_slash_command(kind)
                {
                    let path = self.doc.cursor();
                    self.doc.set_block_attachment(&path, attachment_id);
                    self.refresh_media_cache();
                }
            }
            SlashAction::Database => {
                if self.doc.cursor().column.is_some() {
                    self.doc.execute_slash_command(BlockKind::Table);
                } else if self.doc.execute_slash_command(BlockKind::Paragraph) {
                    if let Some((db_page_id, _db_id, title)) =
                        self.create_database_child_page("Untitled Database")
                    {
                        // Clear any remaining slash query text (e.g. "data" from "/data").
                        let cur = self.doc.cursor();
                        let block_len = self
                            .doc
                            .block_at_cursor_path(&cur)
                            .map(|b| b.plain_text().len())
                            .unwrap_or(0);
                        if block_len > 0 {
                            let start = editor_core::Cursor {
                                block_index: cur.block_index,
                                byte_offset: 0,
                                column: cur.column,
                            };
                            let end = editor_core::Cursor {
                                block_index: cur.block_index,
                                byte_offset: block_len,
                                column: cur.column,
                            };
                            self.doc.place_cursor(start, false);
                            self.doc.place_cursor(end, true);
                            self.doc.backspace();
                        }
                        let start = self.doc.cursor();
                        self.doc.insert_text(&title);
                        let end = self.doc.cursor();
                        self.doc.place_cursor(start, false);
                        self.doc.place_cursor(end, true);
                        self.doc
                            .set_link_target_on_selection(editor_core::LinkTarget::Page(db_page_id));
                        self.doc.place_cursor(end, false);
                    }
                }
            }
            SlashAction::DatabaseInline => {
                if self.doc.cursor().column.is_some() {
                    self.doc.execute_slash_command(BlockKind::Table);
                } else if let Some((_db_page_id, db_id, title)) =
                    self.create_database_child_page("Untitled Database")
                    && self.doc.execute_slash_command(BlockKind::DatabaseView)
                {
                    let cur = self.doc.cursor();
                    let block_len = self
                        .doc
                        .block_at_cursor_path(&cur)
                        .map(|b| b.plain_text().len())
                        .unwrap_or(0);
                    if block_len > 0 {
                        let start = editor_core::Cursor {
                            block_index: cur.block_index,
                            byte_offset: 0,
                            column: cur.column,
                        };
                        let end = editor_core::Cursor {
                            block_index: cur.block_index,
                            byte_offset: block_len,
                            column: cur.column,
                        };
                        self.doc.place_cursor(start, false);
                        self.doc.place_cursor(end, true);
                        self.doc.backspace();
                    }
                    let path = self.doc.cursor();
                    self.doc.set_block_database_ref(
                        &path,
                        Some(editor_core::DatabaseRef {
                            database_id: db_id,
                            view_id: None,
                        }),
                    );
                    self.doc.set_database_view_label(&path, &title);
                }
            }
            SlashAction::Template => {
                if let (Some(storage), Some(page_id)) = (&mut self.storage, self.page_id.clone()) {
                    let next = !storage.is_page_template(&page_id).unwrap_or(false);
                    if let Err(e) = storage.set_page_template(&page_id, next) {
                        eprintln!("set_page_template failed: {e}");
                    }
                    self.doc.execute_slash_command(BlockKind::Paragraph);
                }
            }
            SlashAction::Columns(n) => {
                let path = self.doc.cursor();
                if self.doc.execute_slash_command(BlockKind::Paragraph) {
                    if path.column.is_some() {
                        self.doc.set_column_count(&path, n as usize);
                    } else {
                        self.doc.create_columns(n as usize);
                    }
                }
            }
        }
    }

    pub(crate) fn handle_slash_key(&mut self, logical_key: Key) {
        if self.slash_menu.as_ref().is_some_and(|state| state.closing) {
            return;
        }
        // The slash query is virtual state over the document text in
        // the popup's block. The document's Vim engine drives it: the
        // palette opens in Insert, Esc leaves Insert (keeping the
        // popup), and a second Esc in Normal closes the popup while
        // list navigation stays intercepted in every mode.
        let mode = self.doc_vim.mode();
        match &logical_key {
            Key::Named(NamedKey::Escape) => {
                if mode == vim::VimMode::Normal {
                    self.doc_vim.reset_transient();
                    self.close_slash_menu();
                } else {
                    self.editor_vim_key(logical_key);
                }
                return;
            }
            Key::Named(NamedKey::Enter) => {
                self.activate_slash_selection();
                return;
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = (state.selected + 1) % len;
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Named(NamedKey::Tab) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = if self.modifiers.shift_key() {
                            (state.selected + len - 1) % len
                        } else {
                            (state.selected + 1) % len
                        };
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = (state.selected + len - 1) % len;
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = (state.selected + 8).min(len - 1);
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = state.selected.saturating_sub(8);
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(state) = &mut self.slash_menu {
                    state.selected = 0;
                    state.version = next_version(&mut self.slash_version_counter);
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(state) = &mut self.slash_menu {
                    refresh_slash_filter(state, self.doc.cursor().column.is_some());
                    let len = state.filtered.len();
                    if len > 0 {
                        state.selected = len - 1;
                        state.version = next_version(&mut self.slash_version_counter);
                    }
                }
            }
            Key::Character(s) if s == "/" || s == "?" || s == ":" => {
                // In Normal/Visual mode `/` opens Vim search rather
                // than filtering the command list: close the popup
                // and hand the key to the document engine.
                if !matches!(mode, vim::VimMode::Insert | vim::VimMode::Replace) {
                    self.close_slash_menu();
                    self.editor_vim_key(logical_key);
                    return;
                }
                self.editor_vim_key(logical_key);
                self.sync_slash_query();
                return;
            }
            Key::Character(_) if self.modifiers.control_key() || self.modifiers.super_key() => {
                return;
            }
            Key::Named(NamedKey::Backspace)
            | Key::Named(NamedKey::Delete)
            | Key::Named(NamedKey::Space)
            | Key::Named(NamedKey::ArrowLeft)
            | Key::Named(NamedKey::ArrowRight)
            | Key::Character(_) => {
                self.editor_vim_key(logical_key);
                self.sync_slash_query();
                return;
            }
            _ => {}
        }
        if let Some(state) = &mut self.slash_menu {
            refresh_slash_filter(state, self.doc.cursor().column.is_some());
            let len = state.filtered.len();
            state.start = center_window_start(state.selected, len, 8);
        }
    }

    /// ArrowUp/Down by one page of visual lines falls back to block motion
    /// before the first frame has been rendered.
    pub(crate) fn apply_visual_move(&mut self, line_delta: i32, extend: bool) {
        self.scroll_spring = None;
        self.caret_after = line_delta > 0;
        let result = self.renderer.as_ref().and_then(|renderer| {
            renderer.visual_move_cursor(self.doc.cursor(), line_delta, self.desired_column)
        });
        match result {
            Some((new_cursor, used_x)) => {
                self.desired_column = Some(used_x);
                self.doc.place_cursor(new_cursor, extend);
            }
            None => {
                self.desired_column = None;
                if line_delta < 0 {
                    self.doc.move_up(extend);
                } else {
                    self.doc.move_down(extend);
                }
            }
        }
    }

    pub(crate) fn apply_visual_boundary(&mut self, end: bool, extend: bool) {
        self.caret_after = end;
        let cursor = self.doc.cursor();
        let boundary = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.visual_line_boundary(cursor, end));
        match boundary {
            // Pressing Home/End again at the visual boundary goes to the
            // start/end of the whole block.
            Some(new_cursor) if new_cursor != cursor => {
                self.doc.place_cursor(new_cursor, extend);
            }
            Some(_) => {
                let block_len = self
                    .doc
                    .block_at_cursor_path(&cursor)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                let target = Cursor {
                    block_index: cursor.block_index,
                    byte_offset: if end { block_len } else { 0 },
                    column: cursor.column,
                };
                self.doc.place_cursor(target, extend);
            }
            None => {
                if end {
                    self.doc.move_end(extend);
                } else {
                    self.doc.move_home(extend);
                }
            }
        }
    }

    /// Routes an IME commit to the active text field (same modal
    /// priority as `handle_key`). Commits previously always landed
    /// in the document — even while composing in the title/meta/
    /// sidebar/table editors, the switcher, or behind Settings.
    pub(crate) fn route_ime_commit(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        if self.block_menu.is_some() {
            return;
        }
        if self.switcher.is_some() {
            let mut changed = false;
            if let Some(sw) = &mut self.switcher {
                if sw.closing {
                    return;
                }
                changed = field_ime_commit(sw, &clean);
            }
            if changed {
                self.refresh_switcher();
                if let Some(sw) = &mut self.switcher {
                    sw.start = center_window_start(sw.selected, sw.results.len(), 8);
                }
            }
            return;
        }
        if self.title_edit.is_some() {
            if let Some(edit) = &mut self.title_edit {
                field_ime_commit(edit, &clean);
            }
            return;
        }
        if self
            .meta_edit
            .as_ref()
            .is_some_and(|edit| edit.alpha_spring.target == 0.0)
        {
            return;
        }
        if self.meta_edit.is_some() {
            let mut changed = false;
            if let Some(edit) = &mut self.meta_edit {
                changed = field_ime_commit(edit, &clean);
            }
            if changed {
                self.bump_meta_versions();
            }
            return;
        }
        if self.emoji_picker.is_some() {
            if let Some(picker) = &mut self.emoji_picker
                && !picker.closing
                && field_ime_commit(picker, &clean)
            {
                refresh_emoji_picker(picker);
            }
            return;
        }
        if self.settings_open {
            // No free-text field is active; never leak the commit
            // into the document behind the modal.
            return;
        }
        if self.sidebar_edit.is_some() {
            let mut changed = false;
            if let Some(edit) = &mut self.sidebar_edit {
                changed = field_ime_commit(edit, &clean);
            }
            if changed {
                self.sidebar_version += 1;
            }
            return;
        }
        if self.table_edit.is_some() {
            let mut edit = self.table_edit.take().unwrap();
            let changed = field_ime_commit(&mut edit, &clean);
            self.table_edit = Some(edit);
            if changed {
                self.bump_table_scene();
            }
            return;
        }
        if self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
        {
            let mut changed = false;
            if let Some(db) = &mut self.database {
                changed = field_ime_commit(db, &clean);
            }
            if changed {
                self.db_touch();
            }
            return;
        }
        if self.slash_menu.is_some()
            || self.link_popup.is_some()
            || (self.panel_focus == PanelFocus::Editor && !self.database_focused)
        {
            // Document-focused text entry only accepts IME commits in
            // Insert/Replace mode; Normal/Visual ignore them. Feed
            // character inputs through the engine so insert recording
            // (`.`) and popup syncing stay consistent.
            if !matches!(
                self.doc_vim.mode(),
                vim::VimMode::Insert | vim::VimMode::Replace
            ) {
                return;
            }
            for ch in clean.chars() {
                self.feed_document_vim(vim::VimInput {
                    key: vim::VimKey::Char(ch),
                    ctrl: false,
                    alt: false,
                    shift: false,
                });
            }
            self.desired_column = None;
            self.caret_after = true;
        }
    }

    pub(crate) fn handle_key(&mut self, logical_key: Key) {
        if self.pane_prefix {
            self.pane_prefix = false;
            if let Key::Character(s) = &logical_key {
                match s.to_ascii_lowercase().as_str() {
                    "h" => {
                        self.pane_focus_direction(-1.0, 0.0);
                        return;
                    }
                    "j" => {
                        self.pane_focus_direction(0.0, 1.0);
                        return;
                    }
                    "k" => {
                        self.pane_focus_direction(0.0, -1.0);
                        return;
                    }
                    "l" | "w" => {
                        self.pane_focus_direction(1.0, 0.0);
                        return;
                    }
                    "c" | "q" => {
                        self.pane_close_active();
                        return;
                    }
                    "o" => {
                        self.pane_only_active();
                        return;
                    }
                    "s" => {
                        self.pane_split(app_panes::SplitOrientation::Horizontal);
                        return;
                    }
                    "v" => {
                        self.pane_split(app_panes::SplitOrientation::Vertical);
                        return;
                    }
                    _ => return,
                }
            }
            return;
        }
        // Only enter the Ctrl+W pane prefix when no modal field,
        // popup, or IME preedit owns the keyboard.
        let modal_active = self.ime_preedit.is_some()
            || self.title_edit.is_some()
            || self.meta_edit.is_some()
            || self.switcher.is_some()
            || self.sidebar_edit.is_some()
            || self.table_edit.is_some()
            || self.emoji_picker.is_some()
            || self.settings_open
            || self.block_menu.is_some()
            || self.link_popup.is_some()
            || self.slash_menu.is_some();
        if !modal_active
            && (self.modifiers.control_key() || self.modifiers.super_key())
            && matches!(&logical_key, Key::Character(s) if s.eq_ignore_ascii_case("w"))
        {
            self.pane_prefix = true;
            return;
        }
        // While IME composition is active, character key events
        // are the romaji/dead-key stream — the committed text
        // arrives via Ime::Commit. Never let modal field
        // handlers insert them directly (double insertion).
        if self.ime_preedit.is_some() && matches!(logical_key, Key::Character(_)) {
            return;
        }
        let extend = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let command = self.modifiers.control_key() || self.modifiers.super_key();
        let mut vertical = false;

        // Modal layers first: quick switcher, sidebar rename editing,
        // sidebar navigation, database grid. Global Ctrl shortcuts below
        // still take precedence over sidebar/database focus.
        if self.gutter_drag.is_some() {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.cancel_gutter_drag();
            }
            return;
        }
        if self.tree_drag.is_some() {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.cancel_tree_drag();
            }
            return;
        }
        if self.marquee_drag.is_some() {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.cancel_marquee_drag();
            }
            return;
        }
        if self.block_menu.is_some() {
            self.handle_block_menu_key(logical_key);
            return;
        }
        if self.switcher.is_some() {
            self.handle_switcher_key(logical_key);
            return;
        }
        if self.slash_menu.is_some() {
            self.handle_slash_key(logical_key);
            return;
        }
        if self.title_edit.is_some() {
            self.handle_title_edit_key(logical_key);
            return;
        }
        if self.meta_edit.is_some() {
            self.handle_meta_edit_key(logical_key.clone());
            return;
        }
        if self.link_popup.is_some() && self.handle_link_popup_key(logical_key.clone()) {
            return;
        }
        if self.emoji_picker.is_some() {
            self.handle_emoji_picker_key(logical_key);
            return;
        }
        if self.settings_open {
            self.handle_settings_key(logical_key);
            return;
        }
        if alt && !command && self.buffer_alt_key(&logical_key) {
            return;
        }
        if self.home_open {
            self.handle_home_key(logical_key, command, extend);
            return;
        }
        if self.sidebar_edit.is_some() {
            self.handle_sidebar_edit_key(logical_key);
            return;
        }
        if self.table_edit.is_some() && self.handle_table_edit_key(logical_key.clone()) {
            return;
        }
        if self.handle_table_block_key(logical_key.clone()) {
            return;
        }
        if !command {
            match self.panel_focus {
                PanelFocus::Left => {
                    self.handle_panel_key(PanelSide::Left, logical_key);
                    return;
                }
                PanelFocus::Right => {
                    self.handle_panel_key(PanelSide::Right, logical_key);
                    return;
                }
                PanelFocus::Editor => {}
            }
        }
        if command
            && self.panel_focus != PanelFocus::Editor
            && let Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight) = logical_key
        {
            let delta = if matches!(logical_key, Key::Named(NamedKey::ArrowRight)) {
                16.0
            } else {
                -16.0
            };
            match self.panel_focus {
                PanelFocus::Left => {
                    let width = self.effective_panel_width(PanelSide::Left) + delta;
                    self.resize_panel_to(PanelSide::Left, width);
                }
                PanelFocus::Right => {
                    let width = self.effective_panel_width(PanelSide::Right) - delta;
                    self.resize_panel_to(PanelSide::Right, width);
                }
                PanelFocus::Editor => {}
            }
            return;
        }
        if self.delete_dialog.is_some() {
            match logical_key {
                Key::Named(NamedKey::Enter) => {
                    self.confirm_pending_delete();
                }
                Key::Named(NamedKey::Escape) => {
                    self.delete_dialog = None;
                }
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if self.handle_row_prop_key(&logical_key) {
            return;
        }
        if self.database_focused
            && command
            && self
                .database
                .as_ref()
                .is_some_and(|db| db.editing.is_none())
            && match &logical_key {
                Key::Character(s) => matches!(s.to_lowercase().as_str(), "z" | "y" | "a"),
                Key::Named(
                    NamedKey::Backspace
                    | NamedKey::Delete
                    | NamedKey::ArrowLeft
                    | NamedKey::ArrowRight
                    | NamedKey::ArrowUp
                    | NamedKey::ArrowDown
                    | NamedKey::Home
                    | NamedKey::End
                    | NamedKey::PageUp
                    | NamedKey::PageDown,
                ) => true,
                _ => false,
            }
        {
            return;
        }
        if self.handle_row_prop_key(&logical_key) {
            return;
        }
        if self.database_focused
            && self.database.is_some()
            && (!command
                || self
                    .database
                    .as_ref()
                    .is_some_and(|db| db.editing.is_some()))
        {
            self.handle_database_key(logical_key);
            return;
        }

        if command {
            match &logical_key {
                Key::Character(s) => match s.to_lowercase().as_str() {
                    "a" => {
                        if self.doc.has_block_selection() {
                            self.doc.select_all_blocks();
                        } else {
                            self.doc.select_all();
                        }
                    }
                    "c" => self.copy_selection(),
                    "x" => self.cut_selection(),
                    "v" => self.paste(),
                    "z" => {
                        if extend {
                            self.doc.redo();
                        } else {
                            self.doc.undo();
                        }
                    }
                    "y" => {
                        self.doc.redo();
                    }
                    "r" => {
                        if self.panel_focus == PanelFocus::Editor && !self.database_focused {
                            self.editor_vim_key(logical_key.clone());
                        }
                    }
                    "p" => self.open_switcher(),
                    "d" if alt && !extend => {
                        if !self.database_focused {
                            if self.doc.has_block_selection() {
                                self.doc.duplicate_selected_blocks();
                                self.refresh_media_cache();
                            } else {
                                self.doc.duplicate_block();
                            }
                            self.desired_column = None;
                        }
                    }
                    "d" if extend && alt => self.create_database_current(),
                    "d" if extend => self.open_daily_note(),
                    "b" => self.doc.toggle_bold(),
                    "i" => self.doc.toggle_italic(),
                    "e" if extend => self.open_emoji_picker(),
                    "u" => self.doc.toggle_underline(),
                    "s" => self.sync_storage(true),
                    "o" if extend => self.open_outline_panel(),
                    "o" => self.open_file_dialog(),
                    "n" if extend => {
                        // Folders are root-only (matches the
                        // Explorer create-folder icon).
                        self.create_folder_at_root();
                    }
                    "n" => {
                        if self.panel_focus != PanelFocus::Editor {
                            if let Some(dir) = self.sidebar_context_dir() {
                                self.create_document_in(dir);
                            }
                        } else if self.database_focused && self.database.is_some() {
                            self.add_database_row();
                        } else {
                            self.new_page();
                        }
                    }
                    "\\" => {
                        if extend {
                            self.toggle_panel(PanelSide::Right);
                        } else {
                            self.toggle_panel(PanelSide::Left);
                        }
                    }
                    "k" => self.apply_link_from_clipboard(),
                    "m" if extend => self.insert_media_via_dialog(),
                    "+" | "=" => {
                        let zoom = self.zoom_up();
                        self.apply_zoom(zoom);
                    }
                    "-" | "_" => {
                        let zoom = self.zoom_down();
                        self.apply_zoom(zoom);
                    }
                    "0" => self.apply_zoom(1.0),
                    _ => {}
                },
                Key::Named(NamedKey::Backspace) if alt && !self.database_focused => {
                    if self.doc.has_block_selection() {
                        self.doc.delete_selected_blocks();
                        self.refresh_media_cache();
                    } else {
                        self.doc.delete_block();
                    }
                    self.desired_column = None;
                }
                Key::Named(NamedKey::Backspace) => {
                    if self.doc.has_block_selection() {
                        self.doc.delete_selected_blocks();
                        self.refresh_media_cache();
                    } else {
                        self.doc.delete_word_left();
                    }
                }
                Key::Named(NamedKey::Delete) => {
                    if self.doc.has_block_selection() {
                        self.doc.delete_selected_blocks();
                        self.refresh_media_cache();
                    } else {
                        self.doc.delete_word_right();
                    }
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    self.caret_after = false;
                    self.doc.move_word_left(extend);
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.caret_after = true;
                    self.doc.move_word_right(extend);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.caret_after = false;
                    self.doc.move_block_up(extend);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.caret_after = true;
                    self.doc.move_block_down(extend);
                }
                Key::Named(NamedKey::Home) => {
                    self.caret_after = false;
                    self.doc.place_cursor(
                        Cursor {
                            block_index: 0,
                            column: None,
                            byte_offset: 0,
                        },
                        extend,
                    );
                }
                Key::Named(NamedKey::End) => {
                    self.caret_after = true;
                    let last = self.doc.blocks().len() - 1;
                    let target = Cursor {
                        block_index: last,
                        column: None,
                        byte_offset: self.doc.blocks()[last].byte_len(),
                    };
                    self.doc.place_cursor(target, extend);
                }
                Key::Named(NamedKey::Enter) => {
                    if self.handle_row_prop_key(&logical_key) {
            return;
        }
        if self.database_focused && self.database.is_some() {
                        self.handle_database_key(Key::Named(NamedKey::Enter));
                    } else {
                        self.primary_block_action();
                    }
                }
                Key::Named(NamedKey::Tab) => self.cycle_page(!extend),
                _ => {
                    if self.panel_focus == PanelFocus::Editor && !self.database_focused {
                        self.editor_vim_key(logical_key.clone());
                    }
                }
            }
            if !vertical {
                self.desired_column = None;
            }
            return;
        }

        // Alt+arrows scroll without moving the caret; other Alt+key
        // combinations are not text input.
        if self.modifiers.alt_key() {
            match &logical_key {
                Key::Named(NamedKey::ArrowUp) if extend => {
                    if self.doc.has_block_selection() {
                        self.move_block_selection(false);
                    } else {
                        self.doc.reorder_block_up();
                    }
                    self.desired_column = None;
                }
                Key::Named(NamedKey::ArrowDown) if extend => {
                    if self.doc.has_block_selection() {
                        self.move_block_selection(true);
                    } else {
                        self.doc.reorder_block_down();
                    }
                    self.desired_column = None;
                }
                Key::Named(NamedKey::ArrowUp) => self.queue_scroll(-90.0, false),
                Key::Named(NamedKey::ArrowDown) => self.queue_scroll(90.0, false),
                Key::Named(NamedKey::ArrowLeft) => self.go_back(),
                Key::Named(NamedKey::ArrowRight) => self.go_forward(),
                _ => {}
            }
            return;
        }

        // The main editor is always Vim: every remaining key goes
        // through the document engine (Normal/Insert/Visual/...)
        // rather than the legacy direct-edit match below. F6 still
        // cycles panel focus.
        if matches!(logical_key, Key::Named(NamedKey::F6)) {
            self.cycle_panel_focus();
            return;
        }
        // Insert-mode `/` on an empty text block keeps the slash
        // command menu; Normal-mode `/` is Vim search and reaches
        // the engine directly.
        if self.doc_vim.mode() == vim::VimMode::Insert
            && matches!(&logical_key, Key::Character(s) if s.chars().filter(|c| !c.is_control()).eq(['/']))
            && self.can_open_slash_menu()
        {
            self.editor_vim_key(logical_key);
            self.open_slash_menu();
            return;
        }
        if self.editor_vim_key(logical_key.clone()) {
            return;
        }
        match logical_key {
            Key::Named(NamedKey::F6) => self.cycle_panel_focus(),
            Key::Named(NamedKey::Enter) => {
                if extend {
                    // Shift+Enter: in-block newline for multi-line kinds
                    // (paragraph/quote/code); the core falls back to a
                    // plain split for single-line kinds.
                    self.caret_after = true;
                    self.doc.press_shift_enter();
                } else if self.database.is_some() {
                    self.database_focused = true;
                    self.db_touch();
                } else {
                    self.doc.press_enter()
                }
            }
            Key::Named(NamedKey::Space) => {
                self.caret_after = true;
                self.doc.insert_char(' ');
                self.after_text_insert();
            }
            Key::Named(NamedKey::Backspace) => {
                if self.doc.has_block_selection() {
                    self.doc.delete_selected_blocks();
                    self.refresh_media_cache();
                } else if self.try_confirm_delete_database_block() {
                    // Handled (deleted with confirmation or cancelled).
                } else {
                    self.doc.backspace();
                }
                self.after_text_insert();
            }
            Key::Named(NamedKey::Delete) => {
                if self.doc.has_block_selection() {
                    self.doc.delete_selected_blocks();
                    self.refresh_media_cache();
                } else if self.try_confirm_delete_database_block() {
                    // Handled (deleted with confirmation or cancelled).
                } else {
                    self.doc.delete_forward();
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.caret_after = false;
                self.doc.move_left(extend);
            }
            Key::Named(NamedKey::ArrowRight) => {
                self.caret_after = true;
                self.doc.move_right(extend);
            }
            Key::Named(NamedKey::ArrowUp) => {
                vertical = true;
                self.apply_visual_move(-1, extend);
            }
            Key::Named(NamedKey::ArrowDown) => {
                vertical = true;
                self.apply_visual_move(1, extend);
            }
            Key::Named(NamedKey::Home) => self.apply_visual_boundary(false, extend),
            Key::Named(NamedKey::End) => self.apply_visual_boundary(true, extend),
            Key::Named(NamedKey::PageUp) => {
                vertical = true;
                let lines = self
                    .renderer
                    .as_ref()
                    .map_or(10, |renderer| renderer.page_lines());
                self.apply_visual_move(-lines, extend);
            }
            Key::Named(NamedKey::PageDown) => {
                vertical = true;
                let lines = self
                    .renderer
                    .as_ref()
                    .map_or(10, |renderer| renderer.page_lines());
                self.apply_visual_move(lines, extend);
            }
            Key::Named(NamedKey::Tab) => {
                if extend {
                    self.doc.outdent()
                } else {
                    self.doc.press_tab()
                }
            }
            Key::Named(NamedKey::Escape) => {
                self.doc.clear_selection();
                self.block_select_anchor = None;
            }
            Key::Character(s) => {
                // While IME composition is active, text arrives via
                // Ime::Commit instead of character key events.
                if self.ime_preedit.is_some() {
                    return;
                }
                let chars: Vec<char> = s.chars().filter(|c| !c.is_control()).collect();
                if chars == ['/'] && self.can_open_slash_menu() {
                    self.doc.insert_char('/');
                    self.open_slash_menu();
                } else {
                    self.caret_after = true;
                    for ch in chars {
                        self.doc.insert_char(ch);
                    }
                    self.after_text_insert();
                }
            }
            _ => {}
        }
        if !vertical {
            self.desired_column = None;
        }
    }

    pub(crate) fn resize_direction_at(&self, lx: f32, ly: f32) -> Option<winit::window::ResizeDirection> {
        use winit::window::ResizeDirection;
        if self.window.as_ref().is_some_and(|w| w.is_maximized()) {
            return None;
        }
        let w = self.logical_window_width();
        let h = self.logical_window_height();
        let edge = 4.0;
        let corner = 12.0;
        let on_left = lx <= corner;
        let on_right = lx >= w - corner;
        let on_top = ly <= corner;
        let on_bottom = ly >= h - corner;
        if on_top && on_left {
            return Some(ResizeDirection::NorthWest);
        }
        if on_top && on_right {
            return Some(ResizeDirection::NorthEast);
        }
        if on_bottom && on_left {
            return Some(ResizeDirection::SouthWest);
        }
        if on_bottom && on_right {
            return Some(ResizeDirection::SouthEast);
        }
        if lx <= edge {
            Some(ResizeDirection::West)
        } else if lx >= w - edge {
            Some(ResizeDirection::East)
        } else if ly <= edge {
            Some(ResizeDirection::North)
        } else if ly >= h - edge {
            Some(ResizeDirection::South)
        } else {
            None
        }
    }

    pub(crate) fn handle_mouse_press(&mut self) {
        let pos = self.cursor_pos;
        let now = Instant::now();
        let count = match self.last_click {
            Some((time, prev_pos, count))
                if now.duration_since(time) <= DOUBLE_CLICK_WINDOW
                    && (pos.x - prev_pos.x).powi(2) + (pos.y - prev_pos.y).powi(2) <= 100.0 =>
            {
                count + 1
            }
            _ => 1,
        };
        self.last_click = Some((now, pos, count));
        let (lx, ly) = self.logical_mouse_pos();
        if let Some(dir) = self.resize_direction_at(lx, ly)
            && let Some(window) = &self.window
        {
            let _ = window.drag_resize_window(dir);
            return;
        }
        if self.delete_dialog.is_some() {
            let action = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.delete_dialog_at_point(lx, ly));
            match action {
                Some(0) => self.confirm_pending_delete(),
                Some(1) => self.delete_dialog = None,
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if self.close_warning {
            let action = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.unsaved_dialog_at_point(lx, ly));
            match action {
                Some(0) => {
                    self.sync_storage(true);
                    if !self.has_unsaved_page_changes() {
                        self.close_warning = false;
                        self.quit_requested = true;
                    }
                }
                Some(1) => {
                    if self.save_all_open_panes() {
                        self.close_warning = false;
                        self.quit_requested = true;
                    }
                }
                Some(2) => {
                    self.close_warning = false;
                    self.quit_requested = false;
                    if let Some(window) = &self.window {
                        window.set_title("templnote");
                    }
                }
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if ly < renderer::TOOLBAR_H {
            let control = self
                .renderer
                .as_ref()
                .and_then(|r| r.window_control_at_point(lx, ly));
            if let Some(control) = control {
                if let Some(window) = &self.window {
                    match control {
                        renderer::WindowControl::Minimize => window.set_minimized(true),
                        renderer::WindowControl::Maximize => {
                            window.set_maximized(!window.is_maximized())
                        }
                        renderer::WindowControl::Close => {
                            if self.has_unsaved_page_changes() {
                                self.close_warning = true;
                            } else {
                                self.quit_requested = true;
                            }
                            self.request_redraw();
                        }
                    }
                }
                return;
            }
            if let Some(action) = self
                .renderer
                .as_ref()
                .and_then(|r| r.toolbar_at_point(lx, ly))
            {
                match action {
                    ToolbarAction::ToggleLeft => {
                        if !self.home_open && !self.settings_open {
                            self.toggle_panel(PanelSide::Left);
                        }
                    }
                    ToolbarAction::ToggleRight => {
                        if !self.home_open && !self.settings_open {
                            self.toggle_panel(PanelSide::Right);
                        }
                    }
                    ToolbarAction::Back => self.go_back(),
                    ToolbarAction::Forward => self.go_forward(),
                    ToolbarAction::Home => self.enter_home(),
                    ToolbarAction::Editor => self.enter_editor(),
                    ToolbarAction::Settings => {
                        if !self.settings_open {
                            self.toggle_settings();
                        }
                    }
                    ToolbarAction::Search => self.open_switcher(),
                }
                self.request_redraw();
                return;
            }
            if count > 1 {
                if let Some(window) = &self.window {
                    window.set_maximized(!window.is_maximized());
                }
                self.last_click = None;
            } else if let Some(window) = &self.window {
                let _ = window.drag_window();
            }
            return;
        }
        // Home screen clicks (buttons and recent/favorite rows).
        // Modal popups and the top toolbar keep their own routing.
        if self.home_open
            && ly >= renderer::TOOLBAR_H
            && !(self.left_panel.open && lx < self.effective_panel_width(PanelSide::Left))
            && self.switcher.is_none()
            && !self.settings_open
            && self.emoji_picker.is_none()
        {
            if let Some(hit) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.home_at_point(lx, ly))
            {
                self.activate_home_hit(hit);
            }
            self.request_redraw();
            return;
        }
        // Status-bar settings gear button (topmost status-bar hit).
        if !self.home_open
            && !self.settings_open
            && self
                .renderer
                .as_ref()
                .is_some_and(|renderer| renderer.settings_button_at_point(lx, ly))
        {
            self.toggle_settings();
            self.request_redraw();
            return;
        }
        if !self.home_open
            && !self.settings_open
            && ly >= self.logical_window_height() - renderer::STATUS_H
        {
            if let Some(hit) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.buffer_at_point(lx, ly))
            {
                self.handle_buffer_hit(hit);
            }
            return;
        }
        if self.pane_divider_hit(lx, ly) {
            self.pane_divider_drag = Some((lx, ly));
            self.request_redraw();
            return;
        }
        let left = if self.left_panel.open {
            self.effective_panel_width(PanelSide::Left)
        } else {
            0.0
        };
        let right = if self.right_panel.open {
            self.effective_panel_width(PanelSide::Right)
        } else {
            0.0
        };
        let pane_width = (self.logical_window_width() - left - right).max(0.0);
        let pane_height =
            (self.logical_window_height() - renderer::TOOLBAR_H - renderer::STATUS_H).max(0.0);
        if let Some(target) = self
            .panes
            .tree
            .layout(left, renderer::TOOLBAR_H, pane_width, pane_height)
            .into_iter()
            .find(|r| lx >= r.x && lx <= r.x + r.width && ly >= r.y && ly <= r.y + r.height)
            .map(|r| r.id)
        {
            if target != self.panes.active {
                self.pane_focus(target);
                self.request_redraw();
                return;
            }
        }

        // Scrollbar: grab the thumb to drag, or page on track clicks.
        if let Some(on_thumb) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.scrollbar_at_point(lx, ly))
        {
            if on_thumb {
                let thumb_top = self
                    .renderer
                    .as_ref()
                    .and_then(|r| r.scrollbar_thumb_top())
                    .unwrap_or(ly);
                self.dragging_scrollbar = Some(ly - thumb_top);
            } else if let Some(renderer) = &mut self.renderer {
                let thumb_top = renderer.scrollbar_thumb_top().unwrap_or(ly);
                let view = renderer.logical_height();
                if ly < thumb_top {
                    renderer.scroll_by(-view);
                } else {
                    renderer.scroll_by(view);
                }
            }
            self.request_redraw();
            return;
        }

        // Slash menu clicks.
        // Block gutter context menu clicks.
        if self.block_menu.as_ref().is_some_and(|mb| !mb.closing) {
            let hit = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.block_menu_at_point(lx, ly));
            match hit {
                Some(BlockMenuHit::Sub(i)) => {
                    if let Some(mb) = &mut self.block_menu {
                        mb.sub_selected = i;
                    }
                    self.activate_block_submenu_item(i);
                    self.request_redraw();
                    return;
                }
                Some(BlockMenuHit::Main(i)) => {
                    // Disabled rows (e.g. Move up at the top) are
                    // not clickable: parking the selection bar on
                    // them would strand it where keyboard
                    // navigation deliberately never lands.
                    if self
                        .block_menu
                        .as_ref()
                        .is_some_and(|mb| mb.items.get(i).is_some_and(|it| it.disabled))
                    {
                        return;
                    }
                    if let Some(mb) = &mut self.block_menu {
                        mb.selected = i;
                    }
                    self.activate_block_menu_item(i);
                    self.request_redraw();
                    return;
                }
                Some(BlockMenuHit::Panel) => return,
                None => self.close_block_menu(),
            }
        }
        // Gutter press: capture for click (menu) vs drag (reorder).
        // Ctrl/Cmd+click toggles the block in the multi-block
        // selection, Shift+click extends a contiguous range from
        // the last toggled block (or the caret block); neither
        // starts a drag or opens the menu.
        if let Some(path) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.gutter_at_point(lx, ly))
        {
            let block_path = renderer::cursor_from_path(path, 0);
            let command = self.modifiers.control_key() || self.modifiers.super_key();
            if command {
                let now_selected = self.doc.toggle_block_selected(&block_path);
                self.block_select_anchor = if now_selected {
                    Some(block_path)
                } else if self.doc.has_block_selection() {
                    self.block_select_anchor
                } else {
                    None
                };
                self.request_redraw();
                return;
            }
            if self.modifiers.shift_key() {
                let anchor = self
                    .block_select_anchor
                    .filter(|a| self.doc.block_at_cursor_path(a).is_some())
                    .unwrap_or_else(|| self.doc.cursor());
                self.doc.select_blocks_between(&anchor, &block_path);
                self.request_redraw();
                return;
            }
            // Plain press: grabbing an unselected block leaves
            // multi-block mode (its menu/drag acts on it alone);
            // grabbing a selected one keeps the group active.
            if self.doc.has_block_selection() && !self.doc.is_block_selected(&block_path) {
                self.doc.clear_block_selection();
                self.block_select_anchor = None;
            }
            self.gutter_drag = Some(GutterDrag {
                block_path: renderer::cursor_from_path(path, 0),
                start_x: lx,
                grab_offset_x: 0.0,
                start_y: ly,
                dragging: false,
                grab_offset: 0.0,
            });
            self.request_redraw();
            return;
        }
        // Column separator press: start a width-resize drag (a
        // double-click resets the group to equal widths).
        if let Some((top, boundary)) = self
            .renderer
            .as_ref()
            .and_then(|r| r.separator_at_point(lx, ly))
        {
            if count >= 2 {
                let n = self
                    .doc
                    .blocks()
                    .get(top)
                    .and_then(|b| b.columns.as_ref())
                    .map(|c| c.len())
                    .unwrap_or(0);
                if n >= 2 {
                    self.doc.begin_column_resize();
                    self.doc.set_column_weights(top, vec![1.0; n]);
                }
            } else {
                let weights = self
                    .doc
                    .blocks()
                    .get(top)
                    .map(|b| b.column_weights.clone())
                    .unwrap_or_default();
                self.doc.begin_column_resize();
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_resizing(true);
                }
                self.column_resize = Some(ColumnResizeDrag {
                    top,
                    boundary,
                    start_x: lx,
                    start_weights: weights,
                });
            }
            self.request_redraw();
            return;
        }

        // `[[` link popup clicks (before slash: same corner).
        if self.link_popup.as_ref().is_some_and(|state| !state.closing) {
            if let Some(relative) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.link_popup_at_point(lx, ly))
            {
                if let Some(state) = &mut self.link_popup {
                    state.selected = state.start + relative;
                }
                self.activate_link_popup_selection();
                self.request_redraw();
                return;
            }
            self.close_link_popup();
        }
        if self.slash_menu.as_ref().is_some_and(|state| !state.closing) {
            if let Some(relative) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.slash_at_point(lx, ly))
            {
                if let Some(state) = &mut self.slash_menu {
                    state.selected = state.start + relative;
                }
                self.activate_slash_selection();
                self.request_redraw();
                return;
            }
            // Click outside dismisses the menu; fall through to normal
            // click handling below.
            self.close_slash_menu();
        }

        // Quick switcher clicks.
        if self.switcher.as_ref().is_some_and(|sw| !sw.closing) {
            if let Some(relative) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.switcher_at_point(lx, ly))
            {
                if let Some(sw) = &mut self.switcher {
                    // The renderer reports absolute result indices.
                    sw.selected = relative;
                }
                self.activate_switcher_selection();
            } else {
                self.close_switcher();
            }
            return;
        }

        // Emoji picker clicks insert; outside clicks dismiss.
        if self
            .emoji_picker
            .as_ref()
            .is_some_and(|picker| !picker.closing)
        {
            let chosen = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.emoji_at_point(lx, ly))
                .and_then(|idx| {
                    let picker = self.emoji_picker.as_ref()?;
                    picker
                        .results
                        .get(picker.scroll_row * EMOJI_COLS + idx)
                        .map(|s| s.to_string())
                });
            match chosen {
                Some(chars) => self.insert_picker_emoji(&chars),
                None => self.close_emoji_picker(),
            }
            self.request_redraw();
            return;
        }

        // Settings page clicks: rows select + activate, clicks inside
        // the page do nothing, clicks outside close it (and fall through).
        // With a font dropdown open, clicks pick an option (or close
        // just the dropdown when clicking elsewhere on the page).
        if self.settings_open {
            if self.font_dropdown.as_ref().is_some_and(|dd| !dd.closing) {
                let chosen = self
                    .renderer
                    .as_ref()
                    .and_then(|renderer| renderer.font_dropdown_at_point(lx, ly))
                    .and_then(|idx| {
                        let dd = self.font_dropdown.as_ref()?;
                        let family = dd.options.get(dd.scroll + idx)?;
                        Some((dd.category, family.clone()))
                    });
                if let Some((category, family)) = chosen {
                    self.apply_font_choice(category, &family);
                    self.close_font_dropdown();
                    self.request_redraw();
                    return;
                }
                let in_page = self
                    .renderer
                    .as_ref()
                    .is_some_and(|renderer| renderer.settings_page_at_point(lx, ly));
                self.close_font_dropdown();
                if in_page {
                    self.request_redraw();
                    return;
                }
                self.close_settings();
                self.request_redraw();
                return;
            } else {
                if let Some(frac) = self
                    .renderer
                    .as_ref()
                    .and_then(|renderer| renderer.blur_slider_fraction_at(lx, ly))
                {
                    self.settings_selected = self.blur_settings_row();
                    self.apply_backdrop_blur(frac);
                    self.dragging_blur = true;
                    self.request_redraw();
                    return;
                }
                let (row, in_page) = self.renderer.as_ref().map_or((None, false), |renderer| {
                    (
                        renderer.settings_at_point(lx, ly),
                        renderer.settings_page_at_point(lx, ly),
                    )
                });
                if let Some(row) = row {
                    self.settings_selected = row;
                    self.activate_settings_row(true);
                    self.request_redraw();
                    return;
                }
                if in_page {
                    return;
                }
                self.close_settings();
                self.request_redraw();
                return;
            }
        }

        // Divider drags resize panels.
        if let Some(side) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.divider_at_point(lx))
        {
            self.dragging_divider = Some(side);
            return;
        }

        // Panel header buttons: switcher icons switch the
        // side's item (crossfade+drift; clicking the active
        // item's icon does nothing); Explorer create actions
        // make a document (selected folder, else root) or a
        // folder (always root).
        if let Some((side, button)) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.panel_header_at_point(lx, ly))
        {
            match button {
                HeaderButtonId::Switch(item) => {
                    let current = match side {
                        PanelSide::Left => self.left_panel.item,
                        PanelSide::Right => self.right_panel.item,
                    };
                    if current != Some(item) {
                        self.assign_item_to(side, item);
                    }
                }
                HeaderButtonId::CreateFile => self.create_file_from_explorer(),
                HeaderButtonId::CreateFolder => self.create_folder_at_root(),
            }
            self.request_redraw();
            return;
        }

        // Right panel clicks: the hover trash deletes immediately,
        // otherwise select and activate.
        if self.right_panel.open
            && let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.right_trash_at_point(lx, ly))
        {
            self.delete_node(&node_id);
            self.request_redraw();
            return;
        }
        if self.right_panel.open
            && let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.right_at_point(lx, ly))
        {
            if let Some(path) = Self::outline_path_from_node(&node_id) {
                self.jump_to_outline_block(&path);
                self.request_redraw();
                return;
            }
            self.selected_node = Some(node_id.clone());
            self.panel_focus = PanelFocus::Right;
            self.right_version += 1;
            if node_id.starts_with("meta:")
                || node_id.starts_with("backlink:")
                || node_id.starts_with("brokenlink:")
            {
                self.activate_inspector_row(&node_id);
            } else {
                self.activate_node(&node_id);
            }
            self.request_redraw();
            return;
        }

        // Sidebar clicks: the hover trash deletes immediately,
        // otherwise select and activate.
        if self.left_panel.open && lx < self.effective_panel_width(PanelSide::Left) {
            if let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.sidebar_trash_at_point(lx, ly))
            {
                self.delete_node(&node_id);
                self.request_redraw();
                return;
            }
            if let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.sidebar_at_point(lx, ly))
            {
                // Tree file drag: capture the press on a file
                // row; activation is deferred to release (plain
                // click) so a drag can lift the row into a ghost.
                let file_path = self
                    .tree_nodes
                    .iter()
                    .find(|n| n.node_id == node_id)
                    .and_then(|n| match &n.kind {
                        TreeKind::File(p) => Some(p.clone()),
                        _ => None,
                    });
                if let Some(path) = file_path {
                    let row_rect = self
                        .renderer
                        .as_ref()
                        .and_then(|r| r.sidebar_hit_rect(&node_id))
                        .unwrap_or((
                            0.0,
                            ly,
                            self.effective_panel_width(PanelSide::Left),
                            renderer::SIDEBAR_ROW_H,
                        ));
                    self.tree_drag = Some(TreeDrag {
                        node_id: node_id.clone(),
                        path,
                        start_x: lx,
                        start_y: ly,
                        row_rect,
                        grab_offset_x: 0.0,
                        grab_offset_y: 0.0,
                        target: None,
                        hover_since: None,
                        dragging: false,
                    });
                    self.request_redraw();
                    return;
                }
                if let Some(path) = Self::outline_path_from_node(&node_id) {
                    self.jump_to_outline_block(&path);
                    self.request_redraw();
                    return;
                }
                self.selected_node = Some(node_id.clone());
                self.panel_focus = PanelFocus::Left;
                self.sidebar_version += 1;
                if node_id.starts_with("meta:")
                    || node_id.starts_with("backlink:")
                    || node_id.starts_with("brokenlink:")
                {
                    self.activate_inspector_row(&node_id);
                } else {
                    self.activate_node(&node_id);
                }
                self.request_redraw();
            }
            return;
        }

        // Clicks outside the panels return keyboard focus to the document.
        self.panel_focus = PanelFocus::Editor;

        // Database hits (toolbar pill, sliders, New | v, + Add property,
        // column headers, + New page, cells, and popovers).
        if self.database.is_some() {
            if let Some((hit, hx, hy, hw, hh)) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.db_hit_at_point(lx, ly))
            {
                self.commit_title_edit();
                self.database_focused = true;
                match hit {
                    DbHit::PopoverPanel | DbHit::PopoverNameInput => {
                        if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                            pop.focused_field = 0;
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                    DbHit::PopoverKind(idx) => {
                        if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                            pop.selected_kind_idx =
                                idx.min(app_database::ADD_PROPERTY_KINDS.len() - 1);
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                    DbHit::PopoverConfirm => {
                        let req = self.database.as_ref().and_then(|d| {
                            d.popover.as_ref().map(|pop| {
                                (
                                    pop.name.clone(),
                                    app_database::ADD_PROPERTY_KINDS
                                        .get(pop.selected_kind_idx)
                                        .map(|(k, _)| *k)
                                        .unwrap_or("text"),
                                    pop.options.clone(),
                                )
                            })
                        });
                        if let Some((name, kind, opts)) = req {
                            self.add_database_property(&name, kind, &opts);
                        }
                        self.request_redraw();
                        return;
                    }
                    DbHit::PopoverViewSwitch(vkind) => {
                        self.switch_database_view_kind(vkind);
                        self.request_redraw();
                        return;
                    }
                    DbHit::PopoverNewAction(idx) => {
                        self.close_db_popover();
                        if idx == 0 {
                            self.add_database_row();
                        } else {
                            self.open_db_popover(DbPopoverKind::AddProperty, hx, hy + hh + 6.0);
                        }
                        self.request_redraw();
                        return;
                    }
                    DbHit::PopoverColAction(idx) => {
                        let col = self.database.as_ref().and_then(|d| match d.popover.as_ref()?.kind {
                            DbPopoverKind::ColumnMenu(c) => Some(c),
                            _ => None,
                        });
                        self.close_db_popover();
                        if let Some(col) = col {
                            match idx {
                                0 | 1 => {
                                    let desc = idx == 1;
                                    if let Some(db) = &mut self.database
                                        && let Some(prop) = db.schema.get(col)
                                    {
                                        db.view_config.sorts =
                                            vec![templnote_storage::PropertySort {
                                                property_id: prop.id.clone(),
                                                desc,
                                            }];
                                    }
                                    self.refresh_database_state();
                                }
                                2 => self.delete_database_property(col),
                                _ => {}
                            }
                        }
                        self.request_redraw();
                        return;
                    }
                    DbHit::ViewPill | DbHit::ViewSettings => {
                        self.open_db_popover(DbPopoverKind::ViewSettings, hx, hy + hh + 6.0);
                        self.request_redraw();
                        return;
                    }
                    DbHit::NewRow | DbHit::NewPageRow => {
                        self.close_db_popover();
                        self.add_database_row();
                        self.request_redraw();
                        return;
                    }
                    DbHit::NewMenu => {
                        self.open_db_popover(
                            DbPopoverKind::NewMenu,
                            (hx + hw - 188.0).max(8.0),
                            hy + hh + 6.0,
                        );
                        self.request_redraw();
                        return;
                    }
                    DbHit::AddProperty => {
                        self.open_db_popover(DbPopoverKind::AddProperty, hx, hy + hh + 4.0);
                        self.request_redraw();
                        return;
                    }
                    DbHit::ColumnHeader(c) => {
                        self.open_db_popover(DbPopoverKind::ColumnMenu(c), hx, hy + hh + 4.0);
                        self.request_redraw();
                        return;
                    }
                    DbHit::DatePrevMonth => {
                        if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                            if pop.cal_month == 1 {
                                pop.cal_month = 12;
                                pop.cal_year -= 1;
                            } else {
                                pop.cal_month -= 1;
                            }
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                    DbHit::DateNextMonth => {
                        if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                            if pop.cal_month == 12 {
                                pop.cal_month = 1;
                                pop.cal_year += 1;
                            } else {
                                pop.cal_month += 1;
                            }
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                    DbHit::DateToday => {
                        let (ty, tm, td) = app_database::today_ymd();
                        if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                            pop.cal_year = ty;
                            pop.cal_month = tm;
                            pop.selected_date = Some((ty, tm, td));
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                    DbHit::DateDay(y, m, d) => {
                        let target = self.database.as_ref().and_then(|db| match db.popover.as_ref()?.kind {
                            DbPopoverKind::DatePicker(r, c) => Some((r, c)),
                            _ => None,
                        });
                        if let Some((r, c)) = target {
                            self.set_date_cell_value(r, c, Some((y, m, d)));
                        }
                        self.request_redraw();
                        return;
                    }
                    DbHit::DateClear => {
                        let target = self.database.as_ref().and_then(|db| match db.popover.as_ref()?.kind {
                            DbPopoverKind::DatePicker(r, c) => Some((r, c)),
                            _ => None,
                        });
                        if let Some((r, c)) = target {
                            self.set_date_cell_value(r, c, None);
                        }
                        self.request_redraw();
                        return;
                    }
                    DbHit::OpenRow(row) => {
                        self.close_db_popover();
                        self.toggle_row_side_peek(row);
                        return;
                    }
                    DbHit::Cell(row, col) => {
                        if self
                            .database
                            .as_ref()
                            .is_some_and(|db| db.editing.is_some())
                        {
                            self.commit_cell_edit();
                            if self
                                .database
                                .as_ref()
                                .is_some_and(|db| db.editing.is_some())
                            {
                                self.request_redraw();
                                return;
                            }
                        }
                        let (same_cell, col_kind) = match &self.database {
                            Some(db) => (
                                db.selected == (row, col),
                                db.schema
                                    .get(col)
                                    .map(|p| p.kind.clone())
                                    .unwrap_or_default(),
                            ),
                            None => (false, String::new()),
                        };
                        if col_kind == "date" {
                            self.open_date_picker_popover(row, col, hx, hy + hh + 4.0);
                            self.request_redraw();
                            return;
                        }
                        self.close_db_popover();
                        if let Some(db) = &mut self.database {
                            db.selected = (row, col);
                        }
                        if col_kind == "checkbox" {
                            self.toggle_checkbox_cell();
                        } else if col_kind == "status" || (col_kind == "select" && same_cell) {
                            self.cycle_select_cell();
                        } else if col_kind == "files" {
                            self.pick_files_for_cell(row, col);
                        } else if same_cell
                            && matches!(
                                col_kind.as_str(),
                                "title"
                                    | "text"
                                    | "number"
                                    | "multi_select"
                                    | "url"
                                    | "phone"
                                    | "email"
                                    | "relation"
                            )
                        {
                            let current = self.db_cell_string(row, col);
                            if self.begin_modal_field()
                                && let Some(db) = &mut self.database
                            {
                                let caret = current.len();
                                db.editing = Some(current);
                                db.edit_sel = None;
                                db.edit_caret = caret;
                                db.edit_history = FieldHistory::default();
                                db.vim.reset(false);
                                self.db_glide.clear();
                                db.editor_spring = Spring::new(0.0, 1.0, 340.0, 30.0);
                            }
                        }
                        self.db_touch();
                        self.request_redraw();
                        return;
                    }
                }
            } else if self
                .database
                .as_ref()
                .is_some_and(|db| db.popover.as_ref().is_some_and(|p| p.spring.target > 0.5))
            {
                self.close_db_popover();
                self.request_redraw();
                return;
            }
        }

        // Clicks that miss the grid return focus to the document.
        self.database_focused = false;

        if self.row_props.is_some() {
            if let Some(hit) = self
                .renderer
                .as_ref()
                .and_then(|r| r.row_prop_hit_at_point(lx, ly))
            {
                self.commit_title_edit();
                self.handle_row_prop_hit(hit);
                return;
            }
            if self
                .row_props
                .as_ref()
                .is_some_and(|rp| rp.editing.is_some())
            {
                self.commit_row_prop_edit();
            }
        }
        // Page header hits (cover band/buttons/ghosts, title, tags)
        // take precedence over document caret placement. A press
        // anywhere else first commits an in-progress title edit.
        if self.title_edit.is_some()
            && !self
                .renderer
                .as_ref()
                .is_some_and(|r| r.header_hit_at_point(lx, ly) == Some(HeaderHit::Title))
        {
            self.commit_title_edit();
        }
        if let Some(hit) = self
            .renderer
            .as_ref()
            .and_then(|r| r.header_hit_at_point(lx, ly))
        {
            match hit {
                HeaderHit::CopyPage => {
                    let body = self
                        .doc
                        .blocks()
                        .iter()
                        .map(editor_core::block_to_markdown)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let markdown = if self.page_title.trim().is_empty() {
                        body
                    } else if body.is_empty() {
                        format!("# {}", self.page_title)
                    } else {
                        format!("# {}\n\n{body}", self.page_title)
                    };
                    self.set_clipboard_text(&markdown);
                }
                HeaderHit::ChangeCover | HeaderHit::AddCover => self.pick_cover_image(),
                HeaderHit::RemoveCover => self.remove_cover(),
                HeaderHit::AddTag | HeaderHit::Tag(_) => {
                    // Tags are edited in the Properties inspector.
                    if !self.right_panel.open {
                        self.toggle_panel(PanelSide::Right);
                    }
                    self.activate_meta_row("meta:tags");
                }
                HeaderHit::Title => {
                    if self.title_edit.is_some() {
                        // Click-to-position while editing.
                        let caret_at = self
                            .renderer
                            .as_ref()
                            .and_then(|r| r.title_caret_at_point(lx, ly));
                        if let (Some(caret), Some(edit)) = (caret_at, &mut self.title_edit) {
                            edit.caret = caret.min(edit.buffer.len());
                            while edit.caret > 0 && !edit.buffer.is_char_boundary(edit.caret) {
                                edit.caret -= 1;
                            }
                            edit.anchor = None;
                            edit.history.break_coalescing();
                        }
                    } else {
                        self.begin_title_edit();
                    }
                }
                HeaderHit::CoverBand => {
                    self.cover_drag = Some(CoverDrag {
                        start_x: lx,
                        start_y: ly,
                        start_focal_x: self.cover_focal_x,
                        start_focal_y: self.cover_focal_y,
                    });
                }
            }
            self.request_redraw();
            return;
        }

        // Clicking a media block toggles playback (audio/video) or opens
        // the file externally; images fall through to cursor placement.
        if let Some((_block_idx, att_id, kind)) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.media_at_point(lx, ly))
        {
            match kind {
                BlockKind::Audio => self.toggle_audio(&att_id),
                BlockKind::Video => self.toggle_video(&att_id),
                BlockKind::File => self.open_attachment_externally(&att_id),
                _ => {}
            }
            if kind != BlockKind::Image {
                self.desired_column = None;
                self.request_redraw();
                return;
            }
        }

        // Clicking a todo checkbox toggles it instead of placing the cursor.
        if let Some(cursor) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.todo_checkbox_at_point(lx, ly))
        {
            self.doc.toggle_checked(&cursor);
            self.doc.place_cursor(cursor, false);
            self.desired_column = None;
            self.request_redraw();
            return;
        }

        // Plain click on a footnote reference jumps to its definition.
        if let Some(url) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.link_at_point(lx, ly))
            && let Some(label) = url.strip_prefix("footnote:")
            && let Some(def_idx) =
                self.doc.blocks().iter().position(|b| {
                    b.kind == BlockKind::Footnote && b.language.as_deref() == Some(label)
                })
        {
            self.doc.place_cursor(
                Cursor {
                    block_index: def_idx,
                    column: None,
                    byte_offset: 0,
                },
                false,
            );
            self.desired_column = None;
            self.request_redraw();
            return;
        }

        // Plain click on an internal link navigates to its target
        // (broken targets fall through to caret placement, which
        // also surfaces the broken-link preview). Ctrl+click on an
        // external link opens it in the browser.
        if let Some(href) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.link_at_point(lx, ly))
        {
            let target = editor_core::LinkTarget::parse(&href);
            if target.is_internal()
                && !matches!(target, editor_core::LinkTarget::Citation(_))
                && self.navigate_to_link(&target)
            {
                self.request_redraw();
                return;
            }
            if (self.modifiers.control_key() || self.modifiers.super_key())
                && matches!(target, editor_core::LinkTarget::External(_))
            {
                open_url(&href);
                self.request_redraw();
                return;
            }
        }

        if let Some(toggle_path) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.toggle_at_point(lx, ly))
        {
            let toggle_cursor = renderer::cursor_from_path(toggle_path, 0);
            if self.doc.toggle_collapsed(&toggle_cursor) {
                self.request_redraw();
                return;
            }
        }
        if let Some((tb, tr, tc)) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.doc_table_cell_at_point(lx, ly))
        {
            if self.table_edit.is_some() {
                self.commit_table_edit();
            }
            self.doc.place_cursor(
                Cursor {
                    block_index: tb,
                    column: None,
                    byte_offset: 0,
                },
                false,
            );
            self.start_table_edit(tb, tr, tc);
            self.request_redraw();
            return;
        }
        // Rubber-band marquee: a press on empty canvas (outside
        // every block's text track: margins, gaps, below the
        // content) may become a block-selection drag. Presses
        // on text keep the caret/text-selection flow below;
        // gutter-icon presses were already captured above.
        if count == 1 && !self.database_focused {
            let eligible = self.renderer.as_ref().is_some_and(|r| {
                !r.point_in_text_track(lx, ly)
                    && ly >= renderer::TOOLBAR_H
                    && ly < r.logical_height() - renderer::STATUS_H
            });
            if eligible
                && let Some(start_rp) = self
                    .renderer
                    .as_ref()
                    .and_then(|r| r.nearest_block_at_point(lx, ly))
                && let Some(click_cursor) = self
                    .renderer
                    .as_ref()
                    .and_then(|r| r.cursor_at_point(lx, ly))
            {
                self.marquee_drag = Some(MarqueeDrag {
                    start_x: lx,
                    start_y: ly,
                    start_path: renderer::cursor_from_path(start_rp, 0),
                    click_cursor,
                    base_paths: self.doc.selected_block_paths(),
                    additive: self.modifiers.control_key() || self.modifiers.super_key(),
                    dragging: false,
                });
                self.request_redraw();
                return;
            }
        }
        let Some(cursor) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.cursor_at_point(lx, ly))
        else {
            return;
        };

        match count {
            1 => {
                self.doc.place_cursor(cursor, false);
            }
            2 => {
                self.doc.place_cursor(cursor, false);
                self.doc.select_word_at_cursor();
            }
            _ => {
                // Triple-click: select the whole block.
                let block_len = self
                    .doc
                    .block_at_cursor_path(&cursor)
                    .map(|b| b.byte_len())
                    .unwrap_or(0);
                self.doc.place_cursor(
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: 0,
                        column: cursor.column,
                    },
                    false,
                );
                self.doc.place_cursor(
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: block_len,
                        column: cursor.column,
                    },
                    true,
                );
                self.last_click = Some((now, pos, 0));
            }
        }
        self.dragging = true;
        self.desired_column = None;
        self.caret_after = false;
        self.request_redraw();
    }

    /// Keyboard handling for the settings popup (modal, like the
    /// switcher): arrows move, Enter/Space/Right activate forward,
    /// Left activates backward, Esc closes.
    pub(crate) fn handle_settings_key(&mut self, logical_key: Key) {
        if self.font_dropdown.as_ref().is_some_and(|dd| !dd.closing) {
            self.handle_font_dropdown_key(logical_key);
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_settings();
            }
            Key::Named(NamedKey::ArrowUp) => {
                let count = self.settings_rows().len();
                if count > 0 {
                    self.settings_selected = (self.settings_selected + count - 1) % count;
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                let count = self.settings_rows().len();
                if count > 0 {
                    self.settings_selected = (self.settings_selected + 1) % count;
                }
            }
            Key::Named(NamedKey::Tab) => {
                let count = self.settings_rows().len().max(1);
                if self.modifiers.shift_key() {
                    self.settings_selected = (self.settings_selected + count - 1) % count;
                } else {
                    self.settings_selected = (self.settings_selected + 1) % count;
                }
            }
            Key::Named(NamedKey::Home) => {
                self.settings_selected = 0;
            }
            Key::Named(NamedKey::End) => {
                self.settings_selected = self.settings_rows().len().saturating_sub(1);
            }
            Key::Named(NamedKey::ArrowRight)
            | Key::Named(NamedKey::Enter)
            | Key::Named(NamedKey::Space) => self.activate_settings_row(true),
            Key::Named(NamedKey::ArrowLeft) => self.activate_settings_row(false),
            Key::Character(s) if s == "+" || s == "=" => self.activate_settings_row(true),
            Key::Character(s) if s == "-" => self.activate_settings_row(false),
            _ => {}
        }
    }

    /// Applies a settings row: `forward` picks the "increase/activate"
    /// direction for zoom (Left steps back down).
    pub(crate) fn apply_background(&mut self, spec: String) {
        self.background = spec;
        self.background_version = self.background_version.wrapping_add(1);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_background(&self.background.clone());
        }
        self.mark_settings_dirty();
    }

    /// Applies the current theme preset from the data-driven
    /// registry: palette always follows the preset; the backdrop
    /// follows it too UNLESS a wallpaper is active (wallpaper is
    /// independent and survives preset switches in every theme).
    pub(crate) fn apply_theme_preset(&mut self) {
        let def = renderer::themes::find_preset(&self.theme_preset.clone());
        if let Some(renderer) = &mut self.renderer {
            renderer.set_theme_palette(def.palette.clone());
            if !self.background.starts_with("wallpaper:") {
                match &def.background {
                    renderer::themes::BgDef::Gradient {
                        stops,
                        band_color,
                        band_strength,
                    } => renderer.set_backdrop_gradient(*stops, *band_color, *band_strength),
                    renderer::themes::BgDef::Solid => renderer.set_background("none"),
                }
            }
        }
        if !self.background.starts_with("wallpaper:") {
            self.background = "none".to_string();
            self.background_version = self.background_version.wrapping_add(1);
        }
        self.mark_settings_dirty();
    }

    /// The light/dark family currently in effect: the mode
    /// itself for explicit Light/Dark, the portal preference
    /// (watcher-fed) for System.
    pub(crate) fn resolved_light(&self) -> bool {
        match self.theme_mode {
            ThemeMode::Light => true,
            ThemeMode::Dark => false,
            ThemeMode::System => self.system_light,
        }
    }

    /// Swaps the current preset to its same-family twin of the
    /// resolved mode (dark gradient ↔ light gradient, family
    /// preserved) and applies it.
    pub(crate) fn apply_mode_twin(&mut self) {
        let twin = renderer::themes::twin_id(&self.theme_preset.clone(), self.resolved_light());
        if twin != self.theme_preset {
            self.theme_preset = twin;
        }
        self.apply_theme_preset();
    }

    /// Cycles the Appearance row (Light → Dark → System); the
    /// resolved family re-filters the preset cycle and swaps
    /// the current preset to its twin in that family.
    pub(crate) fn cycle_theme_mode(&mut self, forward: bool) {
        self.theme_mode = self.theme_mode.cycle(forward);
        self.apply_mode_twin();
        self.mark_settings_dirty();
    }

    /// Cycles the Theme row through the registry presets of
    /// the resolved mode only (dark gradients in dark mode,
    /// light gradients in light mode; wallpaper overrides the
    /// backdrop in any preset, blur stays independent).
    pub(crate) fn cycle_theme_preset(&mut self, forward: bool) {
        let filtered = renderer::themes::presets_for_light(self.resolved_light());
        if filtered.is_empty() {
            return;
        }
        let cur = filtered
            .iter()
            .position(|d| d.id == self.theme_preset)
            .unwrap_or(0);
        let next = if forward {
            (cur + 1) % filtered.len()
        } else {
            (cur + filtered.len() - 1) % filtered.len()
        };
        self.theme_preset = filtered[next].id.clone();
        self.apply_theme_preset();
    }

    /// Wallpaper row: Enter/Right opens the image picker (the
    /// image replaces the backdrop in any preset); Left clears
    /// it, restoring the preset's native background.
    pub(crate) fn activate_wallpaper_row(&mut self, forward: bool) {
        if forward {
            if let Some(path) = pick_file_dialog("Choose wallpaper", Some(PickFilter::Images)) {
                self.apply_background(format!("wallpaper:{}", path.display()));
            }
        } else if self.background.starts_with("wallpaper:") {
            self.background = "none".to_string();
            self.apply_theme_preset();
        }
    }

    pub(crate) fn apply_backdrop_blur(&mut self, level: f32) {
        self.backdrop_blur = level.clamp(0.0, 1.0);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_backdrop_blur(self.backdrop_blur);
        }
        self.mark_settings_dirty();
    }

    pub(crate) fn activate_settings_row(&mut self, forward: bool) {
        // Clamp after dynamic row changes (e.g. Clear row removed
        // when its own activation cleared the wallpaper).
        let row_count = self.settings_rows().len();
        if self.settings_selected >= row_count {
            self.settings_selected = row_count.saturating_sub(1);
        }
        // The conditional Clear-wallpaper row (present only
        // while a wallpaper is active) sits right below the
        // Wallpaper row and shifts Blur/Debug/Theme down by one.
        let wallpaper_active = self.settings_wallpaper_active();
        if wallpaper_active
            && self.settings_selected == crate::app_views::SETTINGS_WALLPAPER_ROW + 1
        {
            self.activate_wallpaper_row(false);
            return;
        }
        let row = if wallpaper_active
            && self.settings_selected > crate::app_views::SETTINGS_WALLPAPER_ROW + 1
        {
            self.settings_selected - 1
        } else {
            self.settings_selected
        };
        match row {
            0 => {
                let zoom = if forward {
                    self.zoom_up()
                } else {
                    self.zoom_down()
                };
                self.apply_zoom(zoom);
            }
            1 => self.toggle_panel(PanelSide::Left),
            2 => self.toggle_panel(PanelSide::Right),
            3 => self.open_font_dropdown(FontCategory::Editor),
            4 => self.open_font_dropdown(FontCategory::Ui),
            5 => self.open_font_dropdown(FontCategory::Code),
            6 => self.open_font_dropdown(FontCategory::EditorSize),
            9 => self.activate_wallpaper_row(forward),
            10 => {
                let delta = if forward { 0.1 } else { -0.1 };
                let level = self.backdrop_blur + delta;
                self.apply_backdrop_blur(level);
            }
            11 => {
                self.debug_borders = !self.debug_borders;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_debug_borders(self.debug_borders);
                }
                self.mark_settings_dirty();
            }
            12 => self.cycle_theme_preset(forward),
            13 => self.cycle_theme_mode(forward),
            14 => {
                self.ruled_lines = !self.ruled_lines;
                self.mark_settings_dirty();
            }
            15 => {
                self.line_numbers = !self.line_numbers;
                self.mark_settings_dirty();
            }
            8 => {
                self.snow_theme = !self.snow_theme;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_snow_theme(self.snow_theme);
                }
                self.mark_settings_dirty();
            }
            7 => {
                if forward && let Some(window) = &self.window {
                    let _ = window.request_inner_size(winit::dpi::LogicalSize::new(
                        DEFAULT_WINDOW_WIDTH as f64,
                        DEFAULT_WINDOW_HEIGHT as f64,
                    ));
                }
            }
            _ => {}
        }
    }

    /// Opens the font dropdown for a category, listing every family
    /// available in the font DB (system fonts + bundled defaults).
    pub(crate) fn open_font_dropdown(&mut self, category: FontCategory) {
        self.close_block_menu();
        let (options, selected) = match category {
            FontCategory::EditorSize => {
                let options: Vec<String> = EDITOR_SIZE_LADDER
                    .iter()
                    .map(|pt| format!("{} pt", pt.round() as i32))
                    .collect();
                let selected = EDITOR_SIZE_LADDER
                    .iter()
                    .position(|pt| (*pt - self.editor_font_size).abs() < 0.01)
                    .unwrap_or(2);
                (options, selected)
            }
            FontCategory::Editor | FontCategory::Ui | FontCategory::Code => {
                let current = match category {
                    FontCategory::Editor => self.editor_font.clone(),
                    FontCategory::Ui => self.ui_font.clone(),
                    FontCategory::Code => self.code_font.clone(),
                    // Handled by the outer match arm; value unused.
                    FontCategory::EditorSize => String::new(),
                };
                let mut options = self
                    .renderer
                    .as_mut()
                    .map(|renderer| renderer.available_font_families())
                    .unwrap_or_default();
                if options.is_empty() {
                    options.push(current.clone());
                }
                let selected = options.iter().position(|f| f == &current).unwrap_or(0);
                (options, selected)
            }
        };
        let scroll = (selected / 8) * 8;
        if let Some(dd) = &mut self.font_dropdown {
            dd.closing = false;
            dd.alpha_spring.retarget(1.0);
            dd.category = category;
            dd.options = options;
            dd.selected = selected;
            dd.scroll = scroll;
            dd.sel_spring = Spring::sel(selected as f32);
            return;
        }
        self.font_dropdown = Some(FontDropdownState {
            category,
            options,
            selected,
            scroll,
            alpha_spring: Spring::popup_in(),
            sel_spring: Spring::sel(selected as f32),
            hover_anims: HashMap::new(),
            closing: false,
        });
    }

    pub(crate) fn apply_font_choice(&mut self, category: FontCategory, family: &str) {
        match category {
            FontCategory::Editor => self.editor_font = family.to_string(),
            FontCategory::Ui => self.ui_font = family.to_string(),
            FontCategory::Code => self.code_font = family.to_string(),
            FontCategory::EditorSize => {
                if let Ok(pt) = family.trim_end_matches(" pt").trim().parse::<f32>() {
                    self.editor_font_size = snap_editor_size(pt);
                    if let Some(renderer) = &mut self.renderer {
                        renderer.set_editor_font_size(self.editor_font_size);
                    }
                }
            }
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_fonts(&self.editor_font, &self.ui_font, &self.code_font);
        }
        self.mark_settings_dirty();
    }

    pub(crate) fn handle_font_dropdown_key(&mut self, logical_key: Key) {
        if self.font_dropdown.as_ref().is_some_and(|dd| dd.closing) {
            return;
        }
        enum Action {
            None,
            Close,
            Apply(String),
        }
        let action = {
            let Some(dd) = self.font_dropdown.as_mut() else {
                return;
            };
            let adjust_scroll = |dd: &mut FontDropdownState| {
                dd.scroll = center_window_start(dd.selected, dd.options.len(), 8);
            };
            match logical_key {
                Key::Named(NamedKey::Escape) => Action::Close,
                Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => dd
                    .options
                    .get(dd.selected)
                    .map(|f| Action::Apply(f.clone()))
                    .unwrap_or(Action::None),
                Key::Named(NamedKey::ArrowUp) => {
                    if !dd.options.is_empty() {
                        let len = dd.options.len();
                        dd.selected = (dd.selected + len - 1) % len;
                    }
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if !dd.options.is_empty() {
                        dd.selected = (dd.selected + 1) % dd.options.len();
                    }
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::PageUp) => {
                    dd.selected = dd.selected.saturating_sub(8);
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::PageDown) => {
                    if !dd.options.is_empty() {
                        dd.selected = (dd.selected + 8).min(dd.options.len() - 1);
                    }
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::Home) => {
                    dd.selected = 0;
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::End) => {
                    if !dd.options.is_empty() {
                        dd.selected = dd.options.len() - 1;
                    }
                    adjust_scroll(dd);
                    Action::None
                }
                _ => Action::None,
            }
        };
        match action {
            Action::Close => self.close_font_dropdown(),
            Action::Apply(family) => {
                if let Some(dd) = &self.font_dropdown {
                    let category = dd.category;
                    self.apply_font_choice(category, &family);
                }
                self.close_font_dropdown();
            }
            Action::None => {}
        }
    }

    pub(crate) fn open_emoji_picker(&mut self) {
        self.close_block_menu();
        if !self.begin_modal_field() {
            return;
        }
        self.emoji_glide.clear();
        if let Some(picker) = &mut self.emoji_picker {
            picker.closing = false;
            picker.alpha_spring.retarget(1.0);
            picker.y_spring.retarget(0.0);
            picker.query.clear();
            picker.sel = None;
            picker.caret = 0;
            picker.history = FieldHistory::default();
            picker.vim.reset(true);
            picker.results = filter_emoji("");
            picker.selected = 0;
            picker.scroll_row = 0;
            picker.version += 1;
            return;
        }
        self.emoji_picker = Some(EmojiPickerState {
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            sel_spring: Spring::sel(0.0),
            sel: None,
            caret: 0,
            history: FieldHistory::default(),
            vim: app_fields::FieldVim::new(true),
            hover_anims: HashMap::new(),
            closing: false,
            query: String::new(),
            results: filter_emoji(""),
            selected: 0,
            scroll_row: 0,
            version: 1,
        });
    }

    pub(crate) fn insert_picker_emoji(&mut self, chars: &str) {
        self.close_emoji_picker();
        self.close_settings();
        self.panel_focus = PanelFocus::Editor;
        self.database_focused = false;
        self.doc.insert_str(chars);
        self.desired_column = None;
        self.caret_after = true;
    }

    pub(crate) fn handle_emoji_picker_key(&mut self, logical_key: Key) {
        if self
            .emoji_picker
            .as_ref()
            .is_some_and(|picker| picker.closing)
        {
            return;
        }
        let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
        if ctrl
            && matches!(
                logical_key,
                Key::Character(_)
                    | Key::Named(
                        NamedKey::Backspace
                            | NamedKey::Delete
                            | NamedKey::ArrowLeft
                            | NamedKey::ArrowRight
                    )
            )
        {
            let paste_text = if matches!(&logical_key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
            {
                single_line(&self.clipboard_text())
            } else {
                String::new()
            };
            let mut copied: Option<String> = None;
            if let Some(picker) = &mut self.emoji_picker {
                let changed = field_ctrl_chord(
                    picker,
                    logical_key,
                    self.modifiers,
                    &paste_text,
                    &mut copied,
                );
                if changed {
                    refresh_emoji_picker(picker);
                }
            }
            if let Some(text) = copied {
                self.set_clipboard_text(&text);
            }
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                let close = self
                    .emoji_picker
                    .as_mut()
                    .is_some_and(app_fields::field_escape);
                if close {
                    self.close_emoji_picker();
                } else if let Some(picker) = &mut self.emoji_picker {
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::Enter) => {
                let chosen = self
                    .emoji_picker
                    .as_ref()
                    .and_then(|p| p.results.get(p.selected).map(|s| s.to_string()));
                if let Some(chars) = chosen {
                    self.insert_picker_emoji(&chars);
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if let Some(picker) = &mut self.emoji_picker
                    && !picker.results.is_empty()
                {
                    let len = picker.results.len();
                    picker.selected = (picker.selected + len - 1) % len;
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(picker) = &mut self.emoji_picker
                    && !picker.results.is_empty()
                {
                    picker.selected = (picker.selected + 1) % picker.results.len();
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(picker) = &mut self.emoji_picker
                    && !picker.results.is_empty()
                {
                    let len = picker.results.len();
                    if picker.selected >= EMOJI_COLS {
                        picker.selected -= EMOJI_COLS;
                    } else {
                        let col = picker.selected % EMOJI_COLS;
                        let last_row_start = ((len - 1) / EMOJI_COLS) * EMOJI_COLS;
                        picker.selected = (last_row_start + col).min(len - 1);
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(picker) = &mut self.emoji_picker
                    && !picker.results.is_empty()
                {
                    if picker.selected + EMOJI_COLS < picker.results.len() {
                        picker.selected += EMOJI_COLS;
                    } else {
                        picker.selected %= EMOJI_COLS;
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(picker) = &mut self.emoji_picker {
                    picker.selected = 0;
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(picker) = &mut self.emoji_picker {
                    if !picker.results.is_empty() {
                        picker.selected = picker.results.len() - 1;
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(picker) = &mut self.emoji_picker {
                    picker.selected = picker
                        .selected
                        .saturating_sub(EMOJI_COLS * EMOJI_VISIBLE_ROWS);
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(picker) = &mut self.emoji_picker {
                    if !picker.results.is_empty() {
                        picker.selected = (picker.selected + EMOJI_COLS * EMOJI_VISIBLE_ROWS)
                            .min(picker.results.len() - 1);
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                }
            }
            key => {
                if let Some(picker) = &mut self.emoji_picker {
                    let feed = feed_field_key(picker, &key, self.modifiers);
                    if feed.text_changed {
                        refresh_emoji_picker(picker);
                    } else if feed.changed || feed.mode_changed {
                        picker.version += 1;
                    }
                }
            }
        }
    }
}

/// All picker emojis as (character, lowercase search haystack of
/// CLDR name + shortcodes), skin-tone variants excluded. Built once
/// from the `emojis` data tables — rendering itself uses the system
/// colour-emoji font, so no artwork is bundled.
fn emoji_entries() -> &'static Vec<(&'static str, String)> {
    static ENTRIES: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();
    ENTRIES.get_or_init(|| {
        emojis::iter()
            .filter(|e| !e.name().contains("skin tone"))
            .map(|e| {
                let mut haystack = e.name().to_lowercase();
                for shortcode in e.shortcodes() {
                    haystack.push(' ');
                    haystack.push_str(shortcode);
                }
                (e.as_str(), haystack)
            })
            .collect()
    })
}

fn filter_emoji(query: &str) -> Vec<&'static str> {
    let entries = emoji_entries();
    if query.trim().is_empty() {
        return entries.iter().map(|(ch, _)| *ch).collect();
    }
    let terms: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    entries
        .iter()
        .filter(|(_, haystack)| terms.iter().all(|t| haystack.contains(t)))
        .map(|(ch, _)| *ch)
        .collect()
}

fn refresh_emoji_picker(picker: &mut EmojiPickerState) {
    picker.results = filter_emoji(&picker.query);
    picker.selected = 0;
    picker.scroll_row = 0;
    picker.version += 1;
}

fn adjust_emoji_scroll(picker: &mut EmojiPickerState) {
    if picker.results.is_empty() {
        picker.scroll_row = 0;
        return;
    }
    // Always center the selected row in the visible grid window.
    let row = picker.selected / EMOJI_COLS;
    let total_rows = picker.results.len().div_ceil(EMOJI_COLS);
    let max_row = total_rows.saturating_sub(EMOJI_VISIBLE_ROWS);
    picker.scroll_row = row.saturating_sub(EMOJI_VISIBLE_ROWS / 2).min(max_row);
}

#[cfg(test)]
mod sel_spring_tests {
    use super::Spring;

    #[test]
    fn retarget_sel_full_travel_glide() {
        // One-row step: full travel — value/velocity untouched at
        // retarget time, the spring glides the whole row (~250ms
        // to settle within 0.02 rows) with no wild overshoot.
        let mut sp = Spring::new(0.0, 0.0, 350.0, 37.0);
        sp.retarget_sel(1.0);
        assert_eq!(sp.value, 0.0);
        assert_eq!(sp.velocity, 0.0);
        let mut peak = sp.value;
        for i in 0..66 {
            sp.retarget_sel(1.0);
            sp.step(1.0 / 165.0);
            peak = peak.max(sp.value);
            if i == 16 {
                // ~100ms in: mid-travel between the two rows.
                assert!(
                    (0.35..0.75).contains(&sp.value),
                    "mid-travel value {}",
                    sp.value
                );
            }
        }
        assert!((sp.value - 1.0).abs() < 0.02, "settled value {}", sp.value);
        assert!(peak < 1.1, "overshoot peak {peak}");

        // Wrap-around (last -> first): large-jump catch-up — no
        // sweep through the list; value pulled to within half a
        // row of the target with an approach velocity.
        let mut sp2 = Spring::new(9.0, 9.0, 350.0, 37.0);
        sp2.retarget_sel(0.0);
        assert!((sp2.value - 0.5).abs() < 0.001, "value {}", sp2.value);
        assert!(
            (sp2.velocity + 4.0).abs() < 0.001,
            "velocity {}",
            sp2.velocity
        );
        for _ in 0..90 {
            sp2.retarget_sel(0.0);
            sp2.step(1.0 / 165.0);
        }
        assert!(sp2.value.abs() < 0.05, "settled value {}", sp2.value);

        // Sub-half-row retarget: value/velocity preserved, spring
        // just retargets (no snap, no kick reset).
        let mut sp3 = Spring::new(0.0, 0.0, 350.0, 37.0);
        sp3.velocity = 2.0;
        sp3.retarget_sel(0.3);
        assert_eq!(sp3.value, 0.0);
        assert_eq!(sp3.velocity, 2.0);
        assert_eq!(sp3.target, 0.3);
    }
}

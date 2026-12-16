//! Side panels: toggling, assigning items (File Explorer/Outline),
//! resizing, focus cycling, and panel keyboard handling.
use super::*;

impl App {
    pub(crate) fn move_sidebar_selection(&mut self, side: PanelSide, delta: i32) {
        if self.tree_nodes.is_empty() {
            return;
        }
        let current = self.selected_index().unwrap_or(0) as i32;
        let len = self.tree_nodes.len() as i32;
        let next = (current + delta).rem_euclid(len) as usize;
        self.selected_node = Some(self.tree_nodes[next].node_id.clone());
        self.ensure_selected_visible_for(side);
        self.bump_panel_version(side);
    }

    pub(crate) fn handle_sidebar_edit_key(&mut self, logical_key: Key) {
        // Ctrl/Super chords: select-all, field-local undo/redo,
        // and word-left deletion from the end of the buffer (no
        // caret in this editor; Delete/arrows have nothing
        // forward to act on). Other Ctrl letters are swallowed.
        if (self.modifiers.control_key() || self.modifiers.super_key())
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
            if matches!(logical_key, Key::Named(NamedKey::Backspace)) {
                if let Some(edit) = &mut self.sidebar_edit {
                    let from = word_left_offset(&edit.buffer, edit.buffer.len());
                    if edit.sel.is_some() || from < edit.buffer.len() {
                        edit.history.record(
                            &edit.buffer,
                            edit.buffer.len(),
                            edit.sel.map(|(s, _)| s),
                            FieldEditKind::Delete,
                        );
                        if !take_range_selection(&mut edit.buffer, &mut edit.sel) {
                            edit.buffer.truncate(from);
                        }
                    }
                }
                self.sidebar_version += 1;
            } else if matches!(logical_key, Key::Named(NamedKey::Delete)) {
                if let Some(edit) = &mut self.sidebar_edit
                    && edit.sel.is_some()
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    take_range_selection(&mut edit.buffer, &mut edit.sel);
                    self.sidebar_version += 1;
                }
            } else if let Key::Character(s) = &logical_key {
                let shift = self.modifiers.shift_key();
                match s.to_lowercase().as_str() {
                    "v" => {
                        let text = single_line(&self.clipboard_text());
                        if !text.is_empty()
                            && let Some(edit) = &mut self.sidebar_edit
                        {
                            append_field_insert(
                                &mut edit.buffer,
                                &mut edit.sel,
                                &mut edit.history,
                                &text,
                            );
                            self.sidebar_version += 1;
                        }
                    }
                    "c" => {
                        let text = self
                            .sidebar_edit
                            .as_ref()
                            .map(|e| range_selection_text(&e.buffer, e.sel))
                            .unwrap_or_default();
                        if !text.is_empty() {
                            self.set_clipboard_text(&text);
                        }
                    }
                    "x" => {
                        let text = self
                            .sidebar_edit
                            .as_ref()
                            .map(|e| range_selection_text(&e.buffer, e.sel))
                            .unwrap_or_default();
                        if !text.is_empty() {
                            self.set_clipboard_text(&text);
                            if let Some(edit) = &mut self.sidebar_edit {
                                edit.history.record(
                                    &edit.buffer,
                                    edit.buffer.len(),
                                    edit.sel.map(|(st, _)| st),
                                    FieldEditKind::Delete,
                                );
                                take_range_selection(&mut edit.buffer, &mut edit.sel);
                                self.sidebar_version += 1;
                            }
                        }
                    }
                    _ => {
                let mut changed = false;
                if let Some(edit) = &mut self.sidebar_edit {
                    match s.to_lowercase().as_str() {
                        "a" => {
                            edit.sel = Some((0, edit.buffer.len()));
                            edit.history.break_coalescing();
                            changed = true;
                        }
                        "z" | "y" => {
                            let mut caret = edit.buffer.len();
                            let mut anchor = edit.sel.map(|(st, _)| st);
                            changed = if s.eq_ignore_ascii_case("z") && !shift {
                                edit.history.undo(&mut edit.buffer, &mut caret, &mut anchor)
                            } else {
                                edit.history.redo(&mut edit.buffer, &mut caret, &mut anchor)
                            };
                            edit.sel =
                                anchor.map(|st| (st.min(edit.buffer.len()), edit.buffer.len()));
                        }
                        _ => {}
                    }
                }
                if changed {
                    self.sidebar_version += 1;
                }
                    }
                }
            }
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Enter) => self.commit_sidebar_rename(),
            Key::Named(NamedKey::Escape) => {
                self.sidebar_edit = None;
                self.sidebar_version += 1;
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(edit) = &mut self.sidebar_edit
                    && (edit.sel.is_some() || !edit.buffer.is_empty())
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    if !take_range_selection(&mut edit.buffer, &mut edit.sel) {
                        let from = prev_char_boundary(&edit.buffer, edit.buffer.len());
                        edit.buffer.truncate(from);
                    }
                }
                self.sidebar_version += 1;
            }
            // Space arrives as NamedKey::Space, not Character.
            Key::Named(NamedKey::Space) => {
                if let Some(edit) = &mut self.sidebar_edit {
                    append_field_insert(&mut edit.buffer, &mut edit.sel, &mut edit.history, " ");
                }
                self.sidebar_version += 1;
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(edit) = &mut self.sidebar_edit
                    && edit.sel.is_some()
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    take_range_selection(&mut edit.buffer, &mut edit.sel);
                    self.sidebar_version += 1;
                }
            }
            Key::Character(s) => {
                if let Some(edit) = &mut self.sidebar_edit {
                    let text: String = s.chars().filter(|c| !c.is_control()).collect();
                    if !text.is_empty() {
                        append_field_insert(&mut edit.buffer, &mut edit.sel, &mut edit.history, &text);
                    }
                }
                self.sidebar_version += 1;
            }
            _ => {}
        }
    }

    pub(crate) fn handle_panel_key(&mut self, side: PanelSide, logical_key: Key) {
        let item = match side {
            PanelSide::Left => self.left_panel.item,
            PanelSide::Right => self.right_panel.item,
        };
        if item.is_none() {
            // Unreachable with fixed panel sides (both panels
            // always hold an item after startup migration); keep
            // only focus cycling for safety.
            match logical_key {
                Key::Named(NamedKey::F6) => self.cycle_panel_focus(),
                Key::Named(NamedKey::Escape) | Key::Named(NamedKey::Tab) => {
                    self.panel_focus = PanelFocus::Editor;
                    self.bump_panel_version(side);
                }
                _ => {}
            }
            return;
        }
        if item == Some(PanelItem::Outline) {
            self.handle_outline_key(side, logical_key);
            return;
        }
        if matches!(item, Some(PanelItem::Properties | PanelItem::Backlinks)) {
            self.handle_inspector_key(side, logical_key);
            return;
        }
        match logical_key {
            Key::Named(NamedKey::F6) => self.cycle_panel_focus(),
            Key::Named(NamedKey::Tab) | Key::Named(NamedKey::Escape) => {
                self.panel_focus = PanelFocus::Editor;
                self.bump_panel_version(side);
            }
            Key::Named(NamedKey::ArrowUp) => self.move_sidebar_selection(side, -1),
            Key::Named(NamedKey::ArrowDown) => self.move_sidebar_selection(side, 1),
            Key::Named(NamedKey::PageUp) => self.move_sidebar_selection(side, -10),
            Key::Named(NamedKey::PageDown) => self.move_sidebar_selection(side, 10),
            Key::Named(NamedKey::Home) => {
                if let Some(first) = self.tree_nodes.first() {
                    self.selected_node = Some(first.node_id.clone());
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(last) = self.tree_nodes.last() {
                    self.selected_node = Some(last.node_id.clone());
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                let Some(index) = self.selected_index() else {
                    return;
                };
                let node = self.tree_nodes[index].clone();
                if self.expanded_nodes.remove(&node.node_id) {
                    self.rebuild_library_tree();
                } else {
                    let depth = node.depth;
                    if let Some(parent) = self.tree_nodes[..index]
                        .iter()
                        .rev()
                        .find(|n| n.depth < depth)
                    {
                        self.selected_node = Some(parent.node_id.clone());
                        self.ensure_selected_visible_for(side);
                        self.bump_panel_version(side);
                    }
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                let Some(index) = self.selected_index() else {
                    return;
                };
                let node = self.tree_nodes[index].clone();
                if node.expandable && !self.expanded_nodes.contains(&node.node_id) {
                    self.expanded_nodes.insert(node.node_id.clone());
                    self.rebuild_library_tree();
                } else if let Some(next) = self.tree_nodes.get(index + 1)
                    && next.depth > node.depth
                {
                    self.selected_node = Some(next.node_id.clone());
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(id) = self.selected_node.clone() {
                    self.activate_node(&id);
                }
            }
            Key::Named(NamedKey::F2) => {
                if let Some(index) = self.selected_index() {
                    let node = self.tree_nodes[index].clone();
                    let buffer = match &node.kind {
                        TreeKind::Folder(path) | TreeKind::File(path) => path
                            .file_stem()
                            .map(|x| x.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        // Page labels are bare titles (no icon
                        // prefix to strip): renaming must start
                        // from the full title, not drop word one.
                        _ => node.label.clone(),
                    };
                    if self.begin_modal_field() {
                        self.rename_glide.clear();
                        self.sidebar_edit = Some(SidebarEditState {
                            node_id: node.node_id.clone(),
                            buffer,
                            sel: None,
                            history: FieldHistory::default(),
                        });
                    }
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(id) = self.selected_node.clone() {
                    self.delete_node(&id);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn sidebar_context_dir(&self) -> Option<PathBuf> {
        let node = self
            .selected_node
            .as_ref()
            .and_then(|id| self.tree_nodes.iter().find(|n| &n.node_id == id));
        match node.map(|n| &n.kind) {
            Some(TreeKind::Folder(path)) => Some(path.clone()),
            Some(TreeKind::File(path)) => path.parent().map(Path::to_path_buf),
            Some(
                TreeKind::Page { file, .. }
                | TreeKind::DatabasePage { file, .. }
                | TreeKind::RowPage { file, .. },
            ) => file.parent().map(Path::to_path_buf),
            None => self.library_dir.clone(),
        }
    }

    pub(crate) fn panel_mut(&mut self, side: PanelSide) -> &mut PanelState {
        match side {
            PanelSide::Left => &mut self.left_panel,
            PanelSide::Right => &mut self.right_panel,
        }
    }

    pub(crate) fn bump_panel_version(&mut self, side: PanelSide) {
        match side {
            PanelSide::Left => self.sidebar_version += 1,
            PanelSide::Right => self.right_version += 1,
        }
    }

    pub(crate) fn toggle_panel(&mut self, side: PanelSide) {
        let from = self.effective_panel_width(side);
        let panel = self.panel_mut(side);
        panel.open = !panel.open;
        let now_open = panel.open;
        let to = if now_open {
            self.panel_target_width(side)
        } else {
            0.0
        };
        let anim_slot = match side {
            PanelSide::Left => &mut self.left_panel_anim,
            PanelSide::Right => &mut self.right_panel_anim,
        };
        if anim_slot.is_some() {
            anim_slot.as_mut().expect("checked").retarget(to);
        } else {
            *anim_slot = Some(Spring::new(from, to, 200.0, 15.0));
        }
        if !now_open
            && self.panel_focus
                == match side {
                    PanelSide::Left => PanelFocus::Left,
                    PanelSide::Right => PanelFocus::Right,
                }
        {
            self.panel_focus = PanelFocus::Editor;
        }
        self.bump_panel_version(side);
        self.mark_settings_dirty();
    }

    pub(crate) fn cycle_panel_focus(&mut self) {
        let mut order = vec![PanelFocus::Editor];
        if self.left_panel.open {
            order.insert(0, PanelFocus::Left);
        }
        if self.right_panel.open {
            order.push(PanelFocus::Right);
        }
        let current = order
            .iter()
            .position(|f| *f == self.panel_focus)
            .unwrap_or(0);
        self.panel_focus = order[(current + 1) % order.len()];
        self.sidebar_version += 1;
        self.right_version += 1;
    }

    pub(crate) fn assign_item_to(&mut self, side: PanelSide, item: PanelItem) {
        // Fixed sides: left is always File Explorer; right
        // switches Outline/Properties/Backlinks. Requests for
        // an item on the wrong side are ignored.
        let valid = matches!(
            (side, item),
            (PanelSide::Left, PanelItem::FileExplorer)
                | (
                    PanelSide::Right,
                    PanelItem::Outline | PanelItem::Properties | PanelItem::Backlinks
                )
        );
        if !valid {
            return;
        }
        // Animate the panel sliding open when it was closed (the
        // same spring toggle_panel uses), so assigning an inspector
        // panel feels like opening it, not teleporting.
        let was_open = match side {
            PanelSide::Left => self.left_panel.open,
            PanelSide::Right => self.right_panel.open,
        };
        let from_width = self.effective_panel_width(side);
        // Start the switch crossfade+drift when the item changes:
        // outgoing rows fade/drift out while incoming fade in.
        // Interrupting an in-flight switch continues from its
        // current progress so alphas don't pop.
        {
            let (panel_item, transition_slot) = match side {
                PanelSide::Left => (&mut self.left_panel.item, &mut self.left_panel_transition),
                PanelSide::Right => {
                    (&mut self.right_panel.item, &mut self.right_panel_transition)
                }
            };
            let old = *panel_item;
            if old != Some(item) {
                let start_progress = transition_slot
                    .as_ref()
                    .map_or(0.0, |tr| tr.spring.value.clamp(0.0, 1.0));
                let from = match &*transition_slot {
                    Some(tr) => Some(tr.to),
                    None => old,
                };
                let mut spring = Spring::popup_in();
                spring.value = start_progress;
                *transition_slot = Some(PanelTransition {
                    from,
                    to: item,
                    spring,
                });
            }
            *panel_item = Some(item);
        }
        match side {
            PanelSide::Left => {
                self.left_panel.open = true;
                self.panel_focus = PanelFocus::Left;
            }
            PanelSide::Right => {
                self.right_panel.open = true;
                self.panel_focus = PanelFocus::Right;
            }
        }
        if !was_open {
            let to = self.panel_target_width(side);
            let slot = match side {
                PanelSide::Left => &mut self.left_panel_anim,
                PanelSide::Right => &mut self.right_panel_anim,
            };
            match slot {
                Some(spring) => spring.retarget(to),
                None => *slot = Some(Spring::new(from_width, to, 200.0, 15.0)),
            }
        }
        if matches!(item, PanelItem::Properties | PanelItem::Backlinks)
            && self.selected_node.is_none()
            && let Some(first) = self.inspector_row_ids(item).first().cloned() {
                self.selected_node = Some(first);
            }
        self.sidebar_version += 1;
        self.right_version += 1;
        self.mark_settings_dirty();
    }

    pub(crate) fn open_outline_panel(&mut self) {
        self.assign_item_to(PanelSide::Right, PanelItem::Outline);
        if let Some(first) = self.heading_block_indices().first() {
            self.selected_node = Some(Self::outline_node_id(first));
        }
        self.ensure_selected_visible_for(PanelSide::Right);
    }

    pub(crate) fn heading_block_indices(&self) -> std::rc::Rc<Vec<Cursor>> {
        // Cached by document revision: the outline panel rebuilds
        // per frame, and an uncached scan walks every block (and
        // allocates a full path list) each time. Cleared on page
        // switch alongside the other per-page caches.
        let revision = self.doc.revision();
        if let Some((cached_rev, paths)) = self.heading_cache.borrow().as_ref()
            && *cached_rev == revision
        {
            return paths.clone();
        }
        let paths: std::rc::Rc<Vec<Cursor>> = std::rc::Rc::new(
            self.doc
                .flat_paths()
                .into_iter()
                .filter(|p| {
                    self.doc
                        .block_at_cursor_path(p)
                        .is_some_and(|b| b.kind.heading_level().is_some())
                })
                .collect(),
        );
        *self.heading_cache.borrow_mut() = Some((revision, paths.clone()));
        paths
    }

    /// Encodes a heading path as an outline node id
    /// (`outline:<top>:<column|-1>:<index>`).
    pub(crate) fn outline_node_id(path: &Cursor) -> String {
        let (top, col) = match path.column {
            Some((t, c)) => (t, c as i64),
            None => (path.block_index, -1),
        };
        format!("outline:{top}:{col}:{}", path.block_index)
    }

    /// Decodes an outline node id back to a block path.
    pub(crate) fn outline_path_from_node(id: &str) -> Option<Cursor> {
        let rest = id.strip_prefix("outline:")?;
        let mut parts = rest.split(':');
        let top: usize = parts.next()?.parse().ok()?;
        let col: i64 = parts.next()?.parse().ok()?;
        let index: usize = parts.next()?.parse().ok()?;
        Some(Cursor {
            block_index: index,
            byte_offset: 0,
            column: if col < 0 { None } else { Some((top, col as usize)) },
        })
    }

    pub(crate) fn outline_rows(&self, scroll: f32) -> Vec<SidebarRowView> {
        let row_h = SIDEBAR_ROW_H;
        let headings = self.heading_block_indices();
        if headings.is_empty() {
            return vec![SidebarRowView {
                node_id: "outline:none".to_owned(),
                label: "(No headings)".to_owned(),
                depth: 0,
                y: renderer::TOOLBAR_H + renderer::PANEL_HEADER_H + 8.0,
                selected: false,
                icon: None,
                chevron_down: None,
                chevron_p: 0.0,
                hovered: false,
                hover_p: 0.0,
                alpha: 1.0,
                y_offset: 0.0,
                deletable: false,
                caret: None,
            }];
        }
        let start = (scroll / row_h).floor().max(0.0) as usize;
        headings
            .iter()
            .enumerate()
            .skip(start)
            .take(80)
            .map(|(i, &path)| {
                let Some(block) = self.doc.block_at_cursor_path(&path) else {
                    return SidebarRowView {
                        node_id: Self::outline_node_id(&path),
                        label: String::new(),
                        depth: 0,
                        y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + renderer::PANEL_HEADER_H + 8.0,
                        selected: false,
                        icon: None,
                        chevron_down: None,
                        chevron_p: 0.0,
                        hovered: false,
                        hover_p: 0.0,
                        alpha: 1.0,
                        y_offset: 0.0,
                        deletable: false,
                        caret: None,
                    };
                };
                let level = block.kind.heading_level().unwrap_or(1) as usize;
                let text = block.plain_text();
                let label = if text.trim().is_empty() {
                    format!("Heading {level}")
                } else {
                    text.trim().to_owned()
                };
                let node_id = Self::outline_node_id(&path);
                SidebarRowView {
                    selected: self.selected_node.as_ref() == Some(&node_id),
                    node_id,
                    label,
                    depth: (level - 1) + block.level as usize,
                    y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + renderer::PANEL_HEADER_H + 8.0,
                    icon: None,
                    chevron_down: None,
                    chevron_p: 0.0,
                    hovered: false,
                    hover_p: 0.0,
                    alpha: 1.0,
                    y_offset: 0.0,
                    deletable: false,
                    caret: None,
                }
            })
            .collect()
    }

    pub(crate) fn jump_to_outline_block(&mut self, path: &Cursor) {
        self.doc.place_cursor(*path, false);
        self.panel_focus = PanelFocus::Editor;
        self.database_focused = false;
        self.desired_column = None;
        self.sidebar_version += 1;
        self.right_version += 1;
    }

    pub(crate) fn handle_outline_key(&mut self, side: PanelSide, logical_key: Key) {
        let headings = self.heading_block_indices();
        let current_pos = self.selected_node.as_ref().and_then(|id| {
            let path = Self::outline_path_from_node(id)?;
            headings.iter().position(|&b| b == path)
        });
        match logical_key {
            Key::Named(NamedKey::F6) => self.cycle_panel_focus(),
            Key::Named(NamedKey::Tab) | Key::Named(NamedKey::Escape) => {
                self.panel_focus = PanelFocus::Editor;
                self.bump_panel_version(side);
            }
            Key::Named(NamedKey::ArrowUp) => {
                if !headings.is_empty() {
                    let n = headings.len();
                    let pos = (current_pos.unwrap_or(0) + n - 1) % n;
                    self.selected_node = Some(Self::outline_node_id(&headings[pos]));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if !headings.is_empty() {
                    let pos = (current_pos.unwrap_or(0) + 1) % headings.len();
                    self.selected_node = Some(Self::outline_node_id(&headings[pos]));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(first) = headings.first() {
                    self.selected_node = Some(Self::outline_node_id(first));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(last) = headings.last() {
                    self.selected_node = Some(Self::outline_node_id(last));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if !headings.is_empty() {
                    let pos = current_pos
                        .unwrap_or(0)
                        .saturating_sub(10)
                        .min(headings.len() - 1);
                    self.selected_node = Some(Self::outline_node_id(&headings[pos]));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if !headings.is_empty() {
                    let pos = (current_pos.unwrap_or(0) + 10).min(headings.len() - 1);
                    self.selected_node = Some(Self::outline_node_id(&headings[pos]));
                    self.ensure_selected_visible_for(side);
                    self.bump_panel_version(side);
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(pos) = current_pos {
                    let path = headings[pos];
                    self.jump_to_outline_block(&path);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn resize_panel_to(&mut self, side: PanelSide, width: f32) {
        match side {
            PanelSide::Left => self.left_panel_anim = None,
            PanelSide::Right => self.right_panel_anim = None,
        }
        let window_width = self.logical_window_width();
        let other_width = match side {
            PanelSide::Left if self.right_panel.open => {
                self.effective_panel_width(PanelSide::Right)
            }
            PanelSide::Right if self.left_panel.open => self.effective_panel_width(PanelSide::Left),
            _ => 0.0,
        };
        let max_width = (window_width - other_width - 320.0).clamp(180.0, 1000.0);
        let clamped = width.clamp(180.0, max_width);
        let panel = self.panel_mut(side);
        if let Some(current) = panel.user_width
            && (current - clamped).abs() < 0.5
        {
            return;
        }
        panel.user_width = Some(clamped);
        self.bump_panel_version(side);
        self.mark_settings_dirty();
    }

    /// Current mouse position in logical coordinates (all renderer
    /// hit-testing is logical; winit reports physical pixels).
    pub(crate) fn logical_mouse_pos(&self) -> (f32, f32) {
        let scale = self.renderer.as_ref().map_or(1.0, |r| r.scale());
        (
            self.cursor_pos.x as f32 / scale,
            self.cursor_pos.y as f32 / scale,
        )
    }

    pub(crate) fn logical_window_width(&self) -> f32 {
        self.renderer.as_ref().map_or(1200.0, |r| r.logical_width())
    }

    pub(crate) fn logical_window_height(&self) -> f32 {
        self.renderer.as_ref().map_or(800.0, |r| r.logical_height())
    }

    /// Applies a new user zoom level to the renderer and persists it.
    pub(crate) fn effective_panel_width(&self, side: PanelSide) -> f32 {
        let anim = match side {
            PanelSide::Left => self.left_panel_anim,
            PanelSide::Right => self.right_panel_anim,
        };
        if let Some(spring) = anim {
            return spring.value.clamp(0.0, 1200.0);
        }
        let open = match side {
            PanelSide::Left => self.left_panel.open,
            PanelSide::Right => self.right_panel.open,
        };
        if !open {
            return 0.0;
        }
        self.panel_target_width(side)
    }

    pub(crate) fn panel_target_width(&self, side: PanelSide) -> f32 {
        let (state, min_w, max_w) = match side {
            PanelSide::Left => (&self.left_panel, 220.0, 360.0),
            PanelSide::Right => (&self.right_panel, 240.0, 380.0),
        };
        if let Some(user_width) = state.user_width {
            return clamp_panel_width(user_width, 280.0);
        }
        let window_width = self.logical_window_width();
        (window_width * 0.20).clamp(min_w, max_w)
    }
}

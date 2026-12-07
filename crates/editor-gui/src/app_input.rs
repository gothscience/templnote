//! Input handling: keyboard dispatch (modal layers, command
//! shortcuts, editor keys), mouse press/drag, and the switcher /
//! slash-menu modal logic.
use super::*;

impl App {
    pub(crate) fn primary_block_action(&mut self) {
        let idx = self.doc.cursor().block_index;
        let Some(block) = self.doc.blocks().get(idx) else {
            return;
        };
        let (kind, attachment_id) = (block.kind, block.attachment_id.clone());
        match kind {
            BlockKind::Todo => {
                self.doc.toggle_checked(idx);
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
                let len = self.doc.blocks()[idx].byte_len();
                self.doc.place_cursor(
                    Cursor {
                        block_index: idx,
                        byte_offset: len,
                    },
                    false,
                );
            }
            _ => self.doc.press_enter(),
        }
    }

    pub(crate) fn open_switcher(&mut self) {
        let results = self.search_library_pages("", 50);
        self.switcher = Some(SwitcherState {
            query: String::new(),
            results,
            selected: 0,
            start: 0,
            version: 1,
        });
    }

    pub(crate) fn refresh_switcher(&mut self) {
        let Some(mut sw) = self.switcher.take() else {
            return;
        };
        sw.results = self.search_library_pages(&sw.query.clone(), 50);
        sw.selected = 0;
        sw.start = 0;
        sw.version += 1;
        self.switcher = Some(sw);
    }

    pub(crate) fn activate_switcher_selection(&mut self) {
        let Some(sw) = self.switcher.take() else {
            return;
        };
        let Some(hit) = sw.results.get(sw.selected).cloned() else {
            return;
        };
        let file = PathBuf::from(&hit.file_path);
        let current = self
            .storage
            .as_ref()
            .map(|storage| storage.db_path().to_path_buf());
        if current.as_deref() != Some(file.as_path()) {
            self.open_storage_at(file);
        }
        self.switch_to_page(&hit.page_id);
        self.request_redraw();
    }

    pub(crate) fn handle_switcher_key(&mut self, logical_key: Key) {
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.switcher = None;
            }
            Key::Named(NamedKey::Enter) => self.activate_switcher_selection(),
            Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::Tab) => {
                if let Some(sw) = &mut self.switcher
                    && !sw.results.is_empty()
                {
                    sw.selected = (sw.selected + 1).min(sw.results.len() - 1);
                    if sw.selected >= sw.start + 8 {
                        sw.start = sw.selected - 7;
                    }
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(sw) = &mut self.switcher {
                    sw.selected = sw.selected.saturating_sub(1);
                    if sw.selected < sw.start {
                        sw.start = sw.selected;
                    }
                    sw.version += 1;
                }
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(sw) = &mut self.switcher {
                    sw.query.pop();
                }
                self.refresh_switcher();
            }
            Key::Character(s) => {
                if let Some(sw) = &mut self.switcher {
                    for ch in s.chars().filter(|c| !c.is_control()) {
                        sw.query.push(ch);
                    }
                }
                self.refresh_switcher();
            }
            _ => {}
        }
    }

    pub(crate) fn can_open_slash_menu(&self) -> bool {
        if self.doc.has_selection() {
            return false;
        }
        let block = &self.doc.blocks()[self.doc.cursor().block_index];
        block.is_text_empty() && !matches!(block.kind, BlockKind::Code | BlockKind::Divider)
    }

    pub(crate) fn open_slash_menu(&mut self) {
        self.slash_version_counter += 1;
        self.slash_menu = Some(SlashState {
            query: String::new(),
            selected: 0,
            start: 0,
            version: self.slash_version_counter,
        });
    }

    pub(crate) fn activate_slash_selection(&mut self) {
        let Some(state) = self.slash_menu.take() else {
            return;
        };
        let filtered = slash_filtered_commands(&state.query);
        let Some(&cmd_idx) = filtered.get(state.selected) else {
            return;
        };
        let action = SLASH_COMMANDS[cmd_idx].action;
        match action {
            SlashAction::Block(kind) => {
                self.doc.execute_slash_command(kind);
            }
            SlashAction::Media(kind) => {
                if let Some(path) = pick_file_dialog("Insert Media", None)
                    && let Some((_file_kind, attachment_id)) = self.ingest_media_path(&path)
                    && self.doc.execute_slash_command(kind)
                {
                    let idx = self.doc.cursor().block_index;
                    self.doc.set_block_attachment(idx, attachment_id);
                    self.refresh_media_cache();
                }
            }
            SlashAction::Database => {
                if self.database.is_some() {
                    eprintln!("Slash: page is already a database");
                } else if self.doc.execute_slash_command(BlockKind::Paragraph) {
                    self.create_database_current();
                }
            }
        }
    }

    pub(crate) fn handle_slash_key(&mut self, logical_key: Key) {
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.slash_menu = None;
            }
            Key::Named(NamedKey::Enter) => self.activate_slash_selection(),
            Key::Named(NamedKey::ArrowDown) | Key::Named(NamedKey::Tab) => {
                if let Some(state) = &mut self.slash_menu {
                    let len = slash_filtered_commands(&state.query).len();
                    if len > 0 {
                        state.selected = (state.selected + 1).min(len - 1);
                        if state.selected >= state.start + 8 {
                            state.start = state.selected - 7;
                        }
                        state.version = {
                            self.slash_version_counter += 1;
                            self.slash_version_counter
                        };
                    }
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(state) = &mut self.slash_menu {
                    state.selected = state.selected.saturating_sub(1);
                    if state.selected < state.start {
                        state.start = state.selected;
                    }
                    state.version = {
                        self.slash_version_counter += 1;
                        self.slash_version_counter
                    };
                }
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(state) = &mut self.slash_menu {
                    state.query.pop();
                    state.selected = 0;
                    state.start = 0;
                    state.version = {
                        self.slash_version_counter += 1;
                        self.slash_version_counter
                    };
                }
            }
            Key::Character(s) => {
                if let Some(state) = &mut self.slash_menu {
                    for ch in s.chars().filter(|c| !c.is_control()) {
                        state.query.push(ch);
                    }
                    state.selected = 0;
                    state.start = 0;
                    state.version = {
                        self.slash_version_counter += 1;
                        self.slash_version_counter
                    };
                }
            }
            _ => {}
        }
    }

    /// ArrowUp/Down by one page of visual lines falls back to block motion
    /// before the first frame has been rendered.
    pub(crate) fn apply_visual_move(&mut self, line_delta: i32, extend: bool) {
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
                let block_len = self.doc.blocks()[cursor.block_index].byte_len();
                let target = if end {
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: block_len,
                    }
                } else {
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: 0,
                    }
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

    pub(crate) fn handle_key(&mut self, logical_key: Key) {
        let extend = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();
        let command = self.modifiers.control_key() || self.modifiers.super_key();
        let mut vertical = false;

        // Modal layers first: quick switcher, sidebar rename editing,
        // sidebar navigation, database grid. Global Ctrl shortcuts below
        // still take precedence over sidebar/database focus.
        if self.switcher.is_some() {
            self.handle_switcher_key(logical_key);
            return;
        }
        if self.slash_menu.is_some() {
            self.handle_slash_key(logical_key);
            return;
        }
        if self.sidebar_edit.is_some() {
            self.handle_sidebar_edit_key(logical_key);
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
        if self.database_focused && self.database.is_some() && !command {
            self.handle_database_key(logical_key);
            return;
        }

        if command {
            match &logical_key {
                Key::Character(s) => match s.to_lowercase().as_str() {
                    "a" => self.doc.select_all(),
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
                    "p" => self.open_switcher(),
                    "d" if alt && !extend => {
                        if !self.database_focused {
                            self.doc.duplicate_block();
                            self.desired_column = None;
                        }
                    }
                    "d" if extend => self.create_database_current(),
                    "b" => self.doc.toggle_bold(),
                    "i" => self.doc.toggle_italic(),
                    "u" => self.doc.toggle_underline(),
                    "s" => self.sync_storage(true),
                    "o" if extend => self.open_outline_panel(),
                    "o" => self.open_file_dialog(),
                    "n" if extend => {
                        let dir = self.sidebar_context_dir();
                        if let Some(dir) = dir {
                            self.create_folder_in(dir);
                        }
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
                        let zoom = self.zoom * 1.2;
                        self.apply_zoom(zoom);
                    }
                    "-" | "_" => {
                        let zoom = self.zoom / 1.2;
                        self.apply_zoom(zoom);
                    }
                    "0" => self.apply_zoom(1.0),
                    _ => {}
                },
                Key::Named(NamedKey::Backspace) if alt && !self.database_focused => {
                    self.doc.delete_block();
                    self.desired_column = None;
                }
                Key::Named(NamedKey::Backspace) => self.doc.delete_word_left(),
                Key::Named(NamedKey::Delete) => self.doc.delete_word_right(),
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
                        byte_offset: self.doc.blocks()[last].byte_len(),
                    };
                    self.doc.place_cursor(target, extend);
                }
                Key::Named(NamedKey::Enter) => {
                    if self.database_focused && self.database.is_some() {
                        self.handle_database_key(Key::Named(NamedKey::Enter));
                    } else {
                        self.primary_block_action();
                    }
                }
                Key::Named(NamedKey::Tab) => self.cycle_page(!extend),
                _ => {}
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
                    self.doc.reorder_block_up();
                    self.desired_column = None;
                }
                Key::Named(NamedKey::ArrowDown) if extend => {
                    self.doc.reorder_block_down();
                    self.desired_column = None;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    if let Some(renderer) = &mut self.renderer {
                        renderer.scroll_by_lines(-3.0);
                    }
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if let Some(renderer) = &mut self.renderer {
                        renderer.scroll_by_lines(3.0);
                    }
                }
                Key::Named(NamedKey::ArrowLeft) => self.go_back(),
                Key::Named(NamedKey::ArrowRight) => self.go_forward(),
                _ => {}
            }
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
                self.doc.insert_char(' ')
            }
            Key::Named(NamedKey::Backspace) => self.doc.backspace(),
            Key::Named(NamedKey::Delete) => self.doc.delete_forward(),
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
            Key::Named(NamedKey::Escape) => self.doc.clear_selection(),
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
                }
            }
            _ => {}
        }
        if !vertical {
            self.desired_column = None;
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
        if ly >= self.logical_window_height() - renderer::STATUS_H {
            return;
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

        // Toolbar clicks.
        if let Some(action) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.toolbar_at_point(lx, ly))
        {
            match action {
                ToolbarAction::ToggleLeft => self.toggle_panel(PanelSide::Left),
                ToolbarAction::ToggleRight => self.toggle_panel(PanelSide::Right),
                ToolbarAction::Back => self.go_back(),
                ToolbarAction::Forward => self.go_forward(),
                ToolbarAction::Reload => {
                    self.sync_storage(true);
                    self.reload_from_storage();
                }
            }
            self.request_redraw();
            return;
        }

        // Slash menu clicks.
        if self.slash_menu.is_some() {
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
            self.slash_menu = None;
        }

        // Quick switcher clicks.
        if self.switcher.is_some() {
            if let Some(relative) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.switcher_at_point(lx, ly))
            {
                if let Some(sw) = &mut self.switcher {
                    sw.selected = sw.start + relative;
                }
                self.activate_switcher_selection();
            } else {
                self.switcher = None;
            }
            return;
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

        // Right panel clicks select and activate.
        if self.right_panel.open
            && let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.right_at_point(lx, ly))
        {
            if let Some(item_name) = node_id.strip_prefix("assign:")
                && let Some(item) = PanelItem::from_name(item_name)
            {
                self.assign_item_to(PanelSide::Right, item);
                self.request_redraw();
                return;
            }
            if let Some(block_idx) = node_id
                .strip_prefix("outline:")
                .and_then(|s| s.parse::<usize>().ok())
            {
                self.jump_to_outline_block(block_idx);
                self.request_redraw();
                return;
            }
            self.selected_node = Some(node_id.clone());
            self.panel_focus = PanelFocus::Right;
            self.right_version += 1;
            self.activate_node(&node_id);
            self.request_redraw();
            return;
        }

        // Sidebar clicks select and activate.
        if self.left_panel.open && lx < self.effective_panel_width(PanelSide::Left) {
            if let Some(node_id) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.sidebar_at_point(lx, ly))
            {
                if let Some(item_name) = node_id.strip_prefix("assign:")
                    && let Some(item) = PanelItem::from_name(item_name)
                {
                    self.assign_item_to(PanelSide::Left, item);
                    self.request_redraw();
                    return;
                }
                if let Some(block_idx) = node_id
                    .strip_prefix("outline:")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    self.jump_to_outline_block(block_idx);
                    self.request_redraw();
                    return;
                }
                self.selected_node = Some(node_id.clone());
                self.panel_focus = PanelFocus::Left;
                self.sidebar_version += 1;
                self.activate_node(&node_id);
                self.request_redraw();
            }
            return;
        }

        // Clicks outside the panels return keyboard focus to the document.
        self.panel_focus = PanelFocus::Editor;

        // Database cell clicks focus the grid at that cell.
        if self.database.is_some()
            && let Some((row, col)) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.table_cell_at_point(lx, ly))
        {
            self.database_focused = true;
            if let Some(db) = &mut self.database {
                db.selected = (row, col);
            }
            self.db_touch();
            self.request_redraw();
            return;
        }

        // Clicks that miss the grid return focus to the document.
        self.database_focused = false;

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
            self.doc.toggle_checked(cursor.block_index);
            self.doc.place_cursor(cursor, false);
            self.desired_column = None;
            self.request_redraw();
            return;
        }

        // Ctrl+click on a link opens it (plain click places the caret).
        if (self.modifiers.control_key() || self.modifiers.super_key())
            && let Some(url) = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.link_at_point(lx, ly))
        {
            open_url(&url);
            self.request_redraw();
            return;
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
                let block_len = self.doc.blocks()[cursor.block_index].byte_len();
                self.doc.place_cursor(
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: 0,
                    },
                    false,
                );
                self.doc.place_cursor(
                    Cursor {
                        block_index: cursor.block_index,
                        byte_offset: block_len,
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
}

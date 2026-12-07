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
            dd.grow_spring.retarget(0.0);
        }
    }

    pub(crate) fn close_settings(&mut self) {
        self.settings_open = false;
        if let Some(spring) = &mut self.settings_alpha_spring {
            spring.retarget(0.0);
        }
        if let Some(spring) = &mut self.settings_y_spring {
            spring.retarget(10.0);
        }
        self.close_font_dropdown();
    }

    pub(crate) fn toggle_settings(&mut self) {
        if self.settings_open {
            self.close_settings();
            return;
        }
        self.settings_open = true;
        match &mut self.settings_alpha_spring {
            Some(spring) => spring.retarget(1.0),
            None => {
                self.settings_alpha_spring = Some(Spring::new(0.0, 1.0, 300.0, 30.0));
            }
        }
        match &mut self.settings_y_spring {
            Some(spring) => spring.retarget(0.0),
            None => {
                self.settings_y_spring = Some(Spring::new(10.0, 0.0, 300.0, 24.0));
            }
        }
    }

    pub(crate) fn open_switcher(&mut self) {
        let results = self.search_library_pages("", 50);
        if let Some(sw) = &mut self.switcher {
            // Reopening mid-close: reverse the springs in place.
            sw.closing = false;
            sw.alpha_spring.retarget(1.0);
            sw.y_spring.retarget(0.0);
            sw.query.clear();
            sw.results = results;
            sw.selected = 0;
            sw.start = 0;
            sw.version += 1;
            return;
        }
        self.switcher = Some(SwitcherState {
            query: String::new(),
            results,
            selected: 0,
            start: 0,
            version: 1,
            alpha_spring: Spring::new(0.0, 1.0, 300.0, 30.0),
            y_spring: Spring::new(10.0, 0.0, 300.0, 24.0),
            sel_spring: Spring::new(0.0, 0.0, 300.0, 28.0),
            closing: false,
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
        sw.results = self.search_library_pages(&sw.query.clone(), 50);
        sw.selected = 0;
        sw.start = 0;
        sw.version += 1;
        self.switcher = Some(sw);
    }

    pub(crate) fn activate_switcher_selection(&mut self) {
        let Some(hit) = self
            .switcher
            .as_ref()
            .and_then(|sw| sw.results.get(sw.selected).cloned())
        else {
            return;
        };
        self.close_switcher();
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
        if self.switcher.as_ref().is_some_and(|sw| sw.closing) {
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_switcher();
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
        if let Some(state) = &mut self.slash_menu {
            state.closing = false;
            state.alpha_spring.retarget(1.0);
            state.y_spring.retarget(0.0);
            state.query.clear();
            state.selected = 0;
            state.start = 0;
            state.version = self.slash_version_counter;
            return;
        }
        self.slash_menu = Some(SlashState {
            query: String::new(),
            selected: 0,
            start: 0,
            version: self.slash_version_counter,
            alpha_spring: Spring::new(0.0, 1.0, 300.0, 30.0),
            y_spring: Spring::new(10.0, 0.0, 300.0, 24.0),
            sel_spring: Spring::new(0.0, 0.0, 300.0, 28.0),
            closing: false,
        });
    }

    pub(crate) fn activate_slash_selection(&mut self) {
        let Some(action) = self.slash_menu.as_ref().and_then(|state| {
            let filtered = slash_filtered_commands(&state.query);
            filtered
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
                    let idx = self.doc.cursor().block_index;
                    self.doc.set_callout_kind(idx, variant);
                }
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
        if self.slash_menu.as_ref().is_some_and(|state| state.closing) {
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_slash_menu();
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
        if self.emoji_picker.is_some() {
            self.handle_emoji_picker_key(logical_key);
            return;
        }
        if self.settings_open {
            self.handle_settings_key(logical_key);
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
                Key::Named(NamedKey::ArrowUp) => self.queue_scroll(-90.0),
                Key::Named(NamedKey::ArrowDown) => self.queue_scroll(90.0),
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
        // Status-bar settings gear button (topmost status-bar hit).
        if self
            .renderer
            .as_ref()
            .is_some_and(|renderer| renderer.settings_button_at_point(lx, ly))
        {
            self.toggle_settings();
            self.request_redraw();
            return;
        }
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
                    sw.selected = sw.start + relative;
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
            } else {
                if let Some(frac) = self
                    .renderer
                    .as_ref()
                    .and_then(|renderer| renderer.blur_slider_fraction_at(lx, ly))
                {
                    self.settings_selected = 10;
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
                    byte_offset: 0,
                },
                false,
            );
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

        if let Some(toggle_idx) = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.toggle_at_point(lx, ly))
            && self.doc.toggle_collapsed(toggle_idx)
        {
            self.request_redraw();
            return;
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
                    byte_offset: 0,
                },
                false,
            );
            self.start_table_edit(tb, tr, tc);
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
                self.settings_selected = self.settings_selected.saturating_sub(1);
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.settings_selected = (self.settings_selected + 1).min(10);
            }
            Key::Named(NamedKey::Tab) => {
                if self.modifiers.shift_key() {
                    self.settings_selected = (self.settings_selected + 10) % 11;
                } else {
                    self.settings_selected = (self.settings_selected + 1) % 11;
                }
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

    /// Cycles the Background row through Off + gradient presets
    /// only. Picking a gradient disables any active wallpaper
    /// (the Wallpaper row has its own picker).
    pub(crate) fn cycle_background(&mut self, forward: bool) {
        let options: Vec<String> = vec![
            "none".to_string(),
            "gradient:0".to_string(),
            "gradient:1".to_string(),
            "gradient:2".to_string(),
            "gradient:3".to_string(),
        ];
        // A wallpaper spec has no gradient index: cycling from it
        // lands on the first/last gradient, disabling the wallpaper.
        let cur = options
            .iter()
            .position(|o| o == &self.background)
            .unwrap_or(0);
        let next = if forward {
            options[(cur + 1) % options.len()].clone()
        } else if cur == 0 {
            options[options.len() - 1].clone()
        } else {
            options[cur - 1].clone()
        };
        self.apply_background(next);
    }

    /// Wallpaper row: Enter/Right opens the image picker (choosing
    /// one disables any gradient); Left clears an active wallpaper.
    pub(crate) fn activate_wallpaper_row(&mut self, forward: bool) {
        if forward {
            if let Some(path) = pick_file_dialog("Choose wallpaper", None) {
                self.apply_background(format!("wallpaper:{}", path.display()));
            }
        } else if self.background.starts_with("wallpaper:") {
            self.apply_background("none".to_string());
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
        match self.settings_selected {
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
            8 => self.cycle_background(forward),
            9 => self.activate_wallpaper_row(forward),
            10 => {
                let delta = if forward { 0.1 } else { -0.1 };
                let level = self.backdrop_blur + delta;
                self.apply_backdrop_blur(level);
            }
            7 => {
                self.snow_theme = !self.snow_theme;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_snow_theme(self.snow_theme);
                }
                self.mark_settings_dirty();
            }
            6 => {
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
        let current = match category {
            FontCategory::Editor => self.editor_font.clone(),
            FontCategory::Ui => self.ui_font.clone(),
            FontCategory::Code => self.code_font.clone(),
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
        let scroll = (selected / 8) * 8;
        if let Some(dd) = &mut self.font_dropdown {
            dd.closing = false;
            dd.alpha_spring.retarget(1.0);
            dd.grow_spring.retarget(1.0);
            dd.category = category;
            dd.options = options;
            dd.selected = selected;
            dd.scroll = scroll;
            dd.sel_spring = Spring::new(selected as f32, selected as f32, 300.0, 28.0);
            return;
        }
        self.font_dropdown = Some(FontDropdownState {
            category,
            options,
            selected,
            scroll,
            alpha_spring: Spring::new(0.0, 1.0, 300.0, 30.0),
            grow_spring: Spring::new(0.0, 1.0, 300.0, 24.0),
            sel_spring: Spring::new(selected as f32, selected as f32, 300.0, 28.0),
            closing: false,
        });
    }

    pub(crate) fn apply_font_choice(&mut self, category: FontCategory, family: &str) {
        match category {
            FontCategory::Editor => self.editor_font = family.to_string(),
            FontCategory::Ui => self.ui_font = family.to_string(),
            FontCategory::Code => self.code_font = family.to_string(),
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
                if dd.selected < dd.scroll {
                    dd.scroll = dd.selected;
                } else if dd.selected >= dd.scroll + 8 {
                    dd.scroll = dd.selected - 7;
                }
            };
            match logical_key {
                Key::Named(NamedKey::Escape) => Action::Close,
                Key::Named(NamedKey::Enter) => dd
                    .options
                    .get(dd.selected)
                    .map(|f| Action::Apply(f.clone()))
                    .unwrap_or(Action::None),
                Key::Named(NamedKey::ArrowUp) => {
                    dd.selected = dd.selected.saturating_sub(1);
                    adjust_scroll(dd);
                    Action::None
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if !dd.options.is_empty() {
                        dd.selected = (dd.selected + 1).min(dd.options.len() - 1);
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
        if let Some(picker) = &mut self.emoji_picker {
            picker.closing = false;
            picker.alpha_spring.retarget(1.0);
            picker.y_spring.retarget(0.0);
            picker.query.clear();
            picker.results = filter_emoji("");
            picker.selected = 0;
            picker.scroll_row = 0;
            picker.version += 1;
            return;
        }
        self.emoji_picker = Some(EmojiPickerState {
            alpha_spring: Spring::new(0.0, 1.0, 300.0, 30.0),
            y_spring: Spring::new(10.0, 0.0, 300.0, 24.0),
            sel_spring: Spring::new(0.0, 0.0, 300.0, 28.0),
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
        enum Action {
            None,
            Close,
            Insert(String),
        }
        let action = {
            let Some(picker) = self.emoji_picker.as_mut() else {
                return;
            };
            match logical_key {
                Key::Named(NamedKey::Escape) => Action::Close,
                Key::Named(NamedKey::Enter) => picker
                    .results
                    .get(picker.selected)
                    .map(|s| Action::Insert(s.to_string()))
                    .unwrap_or(Action::None),
                Key::Named(NamedKey::Backspace) => {
                    picker.query.pop();
                    refresh_emoji_picker(picker);
                    Action::None
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    picker.selected = picker.selected.saturating_sub(1);
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::ArrowRight) => {
                    if !picker.results.is_empty() {
                        picker.selected = (picker.selected + 1).min(picker.results.len() - 1);
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::ArrowUp) => {
                    picker.selected = picker.selected.saturating_sub(EMOJI_COLS);
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if !picker.results.is_empty() {
                        picker.selected =
                            (picker.selected + EMOJI_COLS).min(picker.results.len() - 1);
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::Home) => {
                    picker.selected = 0;
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::End) => {
                    if !picker.results.is_empty() {
                        picker.selected = picker.results.len() - 1;
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::PageUp) => {
                    picker.selected = picker
                        .selected
                        .saturating_sub(EMOJI_COLS * EMOJI_VISIBLE_ROWS);
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::PageDown) => {
                    if !picker.results.is_empty() {
                        picker.selected = (picker.selected + EMOJI_COLS * EMOJI_VISIBLE_ROWS)
                            .min(picker.results.len() - 1);
                    }
                    adjust_emoji_scroll(picker);
                    picker.version += 1;
                    Action::None
                }
                Key::Named(NamedKey::Space) => {
                    picker.query.push(' ');
                    refresh_emoji_picker(picker);
                    Action::None
                }
                Key::Character(text) => {
                    if self.modifiers.control_key() || self.modifiers.super_key() {
                        Action::None
                    } else {
                        for ch in text.chars().filter(|c| !c.is_control()) {
                            picker.query.push(ch);
                        }
                        refresh_emoji_picker(picker);
                        Action::None
                    }
                }
                _ => Action::None,
            }
        };
        match action {
            Action::Close => self.close_emoji_picker(),
            Action::Insert(chars) => self.insert_picker_emoji(&chars),
            Action::None => {}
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
    let row = picker.selected / EMOJI_COLS;
    if row < picker.scroll_row {
        picker.scroll_row = row;
    } else if row >= picker.scroll_row + EMOJI_VISIBLE_ROWS {
        picker.scroll_row = row + 1 - EMOJI_VISIBLE_ROWS;
    }
}

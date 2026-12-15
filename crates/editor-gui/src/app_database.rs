//! Database pages: grid state, cell editing, and keyboard handling
//! over the rows/properties stored in the page's `.templ` file.
use super::*;

impl App {
    pub(crate) fn db_touch(&mut self) {
        self.db_version_counter += 1;
        if let Some(db) = &mut self.database {
            db.version = self.db_version_counter;
        }
    }

    pub(crate) fn refresh_database_state(&mut self) {
        let Some(page_id) = self.page_id.clone() else {
            self.database = None;
            return;
        };
        let loaded = match &self.storage {
            Some(storage) => match storage.get_database_for_page(&page_id) {
                Ok(db) => db,
                Err(e) => {
                    eprintln!("Failed to load database: {e}");
                    None
                }
            },
            None => None,
        };
        let Some(db) = loaded else {
            self.database = None;
            self.database_focused = false;
            return;
        };
        let rows_data = match &self.storage {
            Some(storage) => storage.list_rows(&page_id).unwrap_or_default(),
            None => Vec::new(),
        };
        let (mut selected, scroll_x, scroll_y, editing, edit_sel, edit_history, prev_springs, prev_row_count) =
            match &self.database {
                Some(old) if old.page_id == page_id => (
                    old.selected,
                    old.scroll_x,
                    old.scroll_y,
                    old.editing.clone(),
                    old.edit_sel,
                    old.edit_history.clone(),
                    (
                        old.sel_row_spring,
                        old.sel_col_spring,
                        old.editor_spring,
                        old.row_birth,
                    ),
                    old.last_row_count,
                ),
                _ => (
                    (0, 0),
                    0.0,
                    0.0,
                    None,
                    None,
                    FieldHistory::default(),
                    (
                        Spring::sel(0.0),
                        Spring::sel(0.0),
                        Spring::new(0.0, 0.0, 340.0, 30.0),
                        None,
                    ),
                    0,
                ),
            };
        let rows: Vec<DbRow> = rows_data
            .into_iter()
            .map(|row| DbRow {
                page_id: row.page_id,
                title: row.title,
                values: row.properties,
            })
            .collect();
        if !rows.is_empty() {
            selected.0 = selected.0.min(rows.len() - 1);
        } else {
            selected.0 = 0;
        }
        if !db.schema.is_empty() {
            selected.1 = selected.1.min(db.schema.len() - 1);
        }
        self.db_version_counter += 1;
        let row_count = rows.len();
        // Formatted grid strings, rebuilt only here (refresh):
        // the per-frame view builder clones this Rc instead of
        // reformatting every cell.
        let view_rows: std::rc::Rc<Vec<Vec<String>>> = std::rc::Rc::new(
            rows.iter()
                .map(|row| {
                    db.schema
                        .iter()
                        .map(|property| match property.kind.as_str() {
                            "title" => row.title.clone(),
                            "checkbox" => {
                                if row
                                    .values
                                    .get(&property.id)
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(false)
                                {
                                    "\u{2611}".to_owned()
                                } else {
                                    "\u{2610}".to_owned()
                                }
                            }
                            _ => match row.values.get(&property.id) {
                                Some(serde_json::Value::String(s)) => s.clone(),
                                Some(serde_json::Value::Number(n)) => n.to_string(),
                                Some(serde_json::Value::Bool(b)) => b.to_string(),
                                _ => String::new(),
                            },
                        })
                        .collect()
                })
                .collect(),
        );
        self.database = Some(DatabaseState {
            database_id: db.id,
            page_id: db.page_id.clone(),
            schema: db.schema,
            rows,
            view_rows,
            selected,
            editing,
            edit_sel,
            edit_history,
            scroll_x,
            scroll_y,
            version: self.db_version_counter,
            sel_row_spring: prev_springs.0,
            sel_col_spring: prev_springs.1,
            editor_spring: prev_springs.2,
            last_row_count: row_count,
            row_birth: prev_springs.3,
        });
        if row_count > prev_row_count
            && prev_row_count > 0
            && let Some(db) = &mut self.database
        {
            db.row_birth = Some((Instant::now(), row_count - 1));
        }
    }

    pub(crate) fn create_database_current(&mut self) {
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        let schema = vec![
            PropertyDef {
                id: "title".into(),
                name: "Name".into(),
                kind: "title".into(),
                options: vec![],
            },
            PropertyDef {
                id: "status".into(),
                name: "Status".into(),
                kind: "select".into(),
                options: vec!["Todo".into(), "Doing".into(), "Done".into()],
            },
        ];
        let result = match &mut self.storage {
            Some(storage) => storage.create_database(&page_id, &self.page_title.clone(), schema),
            None => return,
        };
        match result {
            Ok(_) => {
                self.refresh_database_state();
                self.database_focused = true;
            }
            Err(e) => eprintln!("Failed to create database: {e}"),
        }
    }

    pub(crate) fn db_cell_string(&self, row: usize, col: usize) -> String {
        let Some(db) = &self.database else {
            return String::new();
        };
        let (Some(row_data), Some(property)) = (db.rows.get(row), db.schema.get(col)) else {
            return String::new();
        };
        if property.kind == "title" {
            return row_data.title.clone();
        }
        match row_data.values.get(&property.id) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        }
    }

    /// Commits the pending cell edit. Returns false when the
    /// commit was refused (invalid number/date or missing
    /// row/property) and the edit is still open.
    pub(crate) fn commit_cell_edit(&mut self) -> bool {
        let Some(db) = &self.database else {
            return true;
        };
        let Some(editing) = db.editing.clone() else {
            return true;
        };
        let (row_idx, col_idx) = db.selected;
        let (Some(row), Some(property)) = (db.rows.get(row_idx), db.schema.get(col_idx)) else {
            return false;
        };
        let row_page = row.page_id.clone();
        let database_id = db.database_id.clone();
        let property_id = property.id.clone();
        let value = match property.kind.as_str() {
            "number" => match editing.trim().parse::<f64>() {
                Ok(n) => serde_json::json!(n),
                Err(_) => {
                    eprintln!("Invalid number: {editing}");
                    return false;
                }
            },
            "date" => {
                let trimmed = editing.trim();
                let valid =
                    trimmed.len() == 10 && trimmed.chars().all(|c| c.is_ascii_digit() || c == '-');
                if !valid {
                    eprintln!("Invalid date (expected YYYY-MM-DD): {editing}");
                    return false;
                }
                serde_json::json!(trimmed)
            }
            _ => serde_json::json!(editing),
        };
        if let Some(db) = &mut self.database {
            db.editing = None;
            db.edit_sel = None;
            db.editor_spring.retarget(0.0);
        }
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.set_property(&row_page, &database_id, &property_id, &value)
        {
            eprintln!("Failed to save cell value: {e}");
        }
        self.refresh_database_state();
        true
    }

    pub(crate) fn cycle_select_cell(&mut self) {
        let Some(db) = &self.database else {
            return;
        };
        let (row_idx, col_idx) = db.selected;
        let (Some(row), Some(property)) = (db.rows.get(row_idx), db.schema.get(col_idx)) else {
            return;
        };
        if property.kind != "select" {
            return;
        }
        let current = row
            .values
            .get(&property.id)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut options = vec![String::new()];
        options.extend(property.options.iter().cloned());
        let index = options.iter().position(|o| *o == current).unwrap_or(0);
        let next = options[(index + 1) % options.len()].clone();
        let row_page = row.page_id.clone();
        let database_id = db.database_id.clone();
        let property_id = property.id.clone();
        if let Some(storage) = &mut self.storage {
            let result = storage.set_property(
                &row_page,
                &database_id,
                &property_id,
                &serde_json::json!(next),
            );
            if let Err(e) = result {
                eprintln!("set_property failed: {e}");
            }
        }
        self.refresh_database_state();
    }

    pub(crate) fn toggle_checkbox_cell(&mut self) {
        let Some(db) = &self.database else {
            return;
        };
        let (row_idx, col_idx) = db.selected;
        let (Some(row), Some(property)) = (db.rows.get(row_idx), db.schema.get(col_idx)) else {
            return;
        };
        if property.kind != "checkbox" {
            return;
        }
        let current = row
            .values
            .get(&property.id)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let row_page = row.page_id.clone();
        let database_id = db.database_id.clone();
        let property_id = property.id.clone();
        if let Some(storage) = &mut self.storage {
            let result = storage.set_property(
                &row_page,
                &database_id,
                &property_id,
                &serde_json::json!(!current),
            );
            if let Err(e) = result {
                eprintln!("set_property failed: {e}");
            }
        }
        self.refresh_database_state();
    }

    pub(crate) fn add_database_row(&mut self) {
        if !self.begin_modal_field() {
            return;
        }
        let Some(page_id) = self.database.as_ref().map(|db| db.page_id.clone()) else {
            return;
        };
        let created = match &mut self.storage {
            Some(storage) => storage.create_row(&page_id, ""),
            None => return,
        };
        match created {
            Ok(_) => {
                self.refresh_database_state();
                if let Some(db) = &mut self.database {
                    if !db.rows.is_empty() {
                        db.selected = (db.rows.len() - 1, 0);
                        // Guarded by the is_empty check above: the
                        // row_birth index must never underflow when
                        // refresh yielded no rows (list_rows error).
                        db.row_birth = Some((Instant::now(), db.rows.len() - 1));
                    }
                    db.editing = Some(String::new());
                    db.edit_sel = None;
                    db.edit_history = FieldHistory::default();
                    self.db_glide.clear();
                    db.editor_spring = Spring::new(0.0, 1.0, 340.0, 30.0);
                }
                self.database_focused = true;
                self.db_touch();
            }
            Err(e) => eprintln!("Failed to add row: {e}"),
        }
    }

    pub(crate) fn delete_current_row(&mut self) {
        let Some(db) = &self.database else {
            return;
        };
        let Some(row) = db.rows.get(db.selected.0) else {
            return;
        };
        let row_page = row.page_id.clone();
        let mut deleted = false;
        if let Some(storage) = &mut self.storage {
            match storage.delete_page(&row_page) {
                Ok(true) => deleted = true,
                Ok(false) => {}
                Err(e) => eprintln!("delete_page failed: {e}"),
            }
        }
        self.refresh_database_state();
        if deleted {
            // No sign anywhere: forced index refresh (the row
            // page must vanish from search/recent immediately),
            // tree rebuild, and trace purge.
            let db_file = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
            if let (Some(index), Some(file)) = (&mut self.index, db_file)
                && let Err(e) = index.refresh_file(&file) {
                    eprintln!("refresh_file failed: {e}");
                }
            self.rebuild_library_tree();
            self.purge_deleted_traces();
            self.refresh_inspector();
        }
    }

    pub(crate) fn ensure_cell_visible(&mut self) {
        let Some(db) = &mut self.database else {
            return;
        };
        let (row, col) = db.selected;
        let col_x: f32 = db
            .schema
            .iter()
            .enumerate()
            .take(col)
            .map(|(i, _)| if i == 0 { DB_FIRST_COL_W } else { DB_COL_W })
            .sum();
        let col_w = if col == 0 { DB_FIRST_COL_W } else { DB_COL_W };
        let cell_y = row as f32 * DB_ROW_H;
        if cell_y < db.scroll_y {
            db.scroll_y = cell_y;
        } else if cell_y + DB_ROW_H > db.scroll_y + 400.0 {
            db.scroll_y = cell_y + DB_ROW_H - 400.0;
        }
        if col_x < db.scroll_x {
            db.scroll_x = col_x;
        } else if col_x + col_w > db.scroll_x + 600.0 {
            db.scroll_x = col_x + col_w - 600.0;
        }
    }

    pub(crate) fn handle_database_key(&mut self, logical_key: Key) {
        if self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
        {
            // Ctrl/Super chords act on the cell editor itself:
            // select-all, field-local undo/redo, word-left delete
            // from the end (no caret; forward ops are no-ops).
            // Other Ctrl letters are swallowed, never inserted.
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
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                    {
                        let from = word_left_offset(editing, editing.len());
                        if db.edit_sel.is_some() || from < editing.len() {
                            db.edit_history.record(
                                editing,
                                editing.len(),
                                db.edit_sel.map(|(s, _)| s),
                                FieldEditKind::Delete,
                            );
                            if !take_range_selection(editing, &mut db.edit_sel) {
                                editing.truncate(from);
                            }
                        }
                    }
                } else if matches!(logical_key, Key::Named(NamedKey::Delete)) {
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                        && db.edit_sel.is_some()
                    {
                        db.edit_history.record(
                            editing,
                            editing.len(),
                            db.edit_sel.map(|(s, _)| s),
                            FieldEditKind::Delete,
                        );
                        take_range_selection(editing, &mut db.edit_sel);
                    }
                } else if let Key::Character(s) = &logical_key {
                    let shift = self.modifiers.shift_key();
                    match s.to_lowercase().as_str() {
                        "v" => {
                            let text = single_line(&self.clipboard_text());
                            if !text.is_empty()
                                && let Some(db) = &mut self.database
                                && let Some(editing) = &mut db.editing
                            {
                                append_field_insert(
                                    editing,
                                    &mut db.edit_sel,
                                    &mut db.edit_history,
                                    &text,
                                );
                            }
                        }
                        "c" => {
                            let text = self
                                .database
                                .as_ref()
                                .and_then(|db| {
                                    db.editing
                                        .as_ref()
                                        .map(|e| range_selection_text(e, db.edit_sel))
                                })
                                .unwrap_or_default();
                            if !text.is_empty() {
                                self.set_clipboard_text(&text);
                            }
                        }
                        "x" => {
                            let text = self
                                .database
                                .as_ref()
                                .and_then(|db| {
                                    db.editing
                                        .as_ref()
                                        .map(|e| range_selection_text(e, db.edit_sel))
                                })
                                .unwrap_or_default();
                            if !text.is_empty() {
                                self.set_clipboard_text(&text);
                                if let Some(db) = &mut self.database
                                    && let Some(editing) = &mut db.editing
                                {
                                    db.edit_history.record(
                                        editing,
                                        editing.len(),
                                        db.edit_sel.map(|(st, _)| st),
                                        FieldEditKind::Delete,
                                    );
                                    take_range_selection(editing, &mut db.edit_sel);
                                }
                            }
                        }
                        _ => {
                            if let Some(db) = &mut self.database
                                && let Some(editing) = &mut db.editing
                            {
                                match s.to_lowercase().as_str() {
                                    "a" => {
                                        db.edit_sel = Some((0, editing.len()));
                                        db.edit_history.break_coalescing();
                                    }
                                    "z" | "y" => {
                                        let mut caret = editing.len();
                                        let mut anchor = db.edit_sel.map(|(st, _)| st);
                                        let changed = if s.eq_ignore_ascii_case("z") && !shift {
                                            db.edit_history.undo(editing, &mut caret, &mut anchor)
                                        } else {
                                            db.edit_history.redo(editing, &mut caret, &mut anchor)
                                        };
                                        if changed {
                                            db.edit_sel = anchor
                                                .map(|st| (st.min(editing.len()), editing.len()));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                self.db_touch();
                return;
            }
            match logical_key {
                Key::Named(NamedKey::Enter) => {
                    self.commit_cell_edit();
                }
                Key::Named(NamedKey::Escape) => {
                    if let Some(db) = &mut self.database {
                        db.editing = None;
                        db.edit_sel = None;
                        db.editor_spring.retarget(0.0);
                    }
                    self.db_touch();
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                        && (db.edit_sel.is_some() || !editing.is_empty())
                    {
                        db.edit_history.record(
                            editing,
                            editing.len(),
                            db.edit_sel.map(|(s, _)| s),
                            FieldEditKind::Delete,
                        );
                        if !take_range_selection(editing, &mut db.edit_sel) {
                            let from = prev_char_boundary(editing, editing.len());
                            editing.truncate(from);
                        }
                    }
                    self.db_touch();
                }
                Key::Named(NamedKey::Delete) => {
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                        && db.edit_sel.is_some()
                    {
                        db.edit_history.record(
                            editing,
                            editing.len(),
                            db.edit_sel.map(|(s, _)| s),
                            FieldEditKind::Delete,
                        );
                        take_range_selection(editing, &mut db.edit_sel);
                    }
                    self.db_touch();
                }
                Key::Named(NamedKey::Tab) => {
                    // Only recurse when the commit actually closed
                    // the edit; on refusal (invalid number/date)
                    // stay editing instead of recursing forever.
                    if self.commit_cell_edit() {
                        self.handle_database_key(Key::Named(NamedKey::Tab));
                    }
                }
                Key::Named(NamedKey::Space) => {
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                    {
                        append_field_insert(editing, &mut db.edit_sel, &mut db.edit_history, " ");
                    }
                    self.db_touch();
                }
                Key::Character(s) => {
                    if let Some(db) = &mut self.database
                        && let Some(editing) = &mut db.editing
                    {
                        let text: String = s.chars().filter(|c| !c.is_control()).collect();
                        if !text.is_empty() {
                            append_field_insert(editing, &mut db.edit_sel, &mut db.edit_history, &text);
                        }
                    }
                    self.db_touch();
                }
                _ => {}
            }
            return;
        }
        let Some(db) = &self.database else {
            return;
        };
        let (row_count, col_count) = (db.rows.len(), db.schema.len());
        if self.modifiers.alt_key() && matches!(logical_key, Key::Named(NamedKey::Backspace)) {
            self.delete_current_row();
            return;
        }
        if row_count == 0 || col_count == 0 {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.database_focused = false;
            }
            return;
        }
        // Clamp once at the use site: everything below indexes
        // db.schema/db.rows by these values (the refresh path
        // also clamps, but the invariant shouldn't rely on it).
        let (mut row, mut col) = (
            db.selected.0.min(row_count - 1),
            db.selected.1.min(col_count - 1),
        );
        match logical_key {
            Key::Named(NamedKey::ArrowUp) => row = row.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => row = (row + 1).min(row_count - 1),
            Key::Named(NamedKey::ArrowLeft) => col = col.saturating_sub(1),
            Key::Named(NamedKey::ArrowRight) => col = (col + 1).min(col_count - 1),
            Key::Named(NamedKey::Home) => col = 0,
            Key::Named(NamedKey::End) => col = col_count - 1,
            Key::Named(NamedKey::Tab) => {
                if self.modifiers.shift_key() {
                    if col == 0 {
                        row = row.saturating_sub(1);
                        col = col_count - 1;
                    } else {
                        col -= 1;
                    }
                } else {
                    col += 1;
                    if col >= col_count {
                        col = 0;
                        row = (row + 1).min(row_count - 1);
                    }
                }
            }
            Key::Named(NamedKey::Escape) => {
                self.database_focused = false;
                return;
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Space) => {
                let kind = db.schema[col].kind.clone();
                match kind.as_str() {
                    "checkbox" => self.toggle_checkbox_cell(),
                    "select" => self.cycle_select_cell(),
                    "title" | "text" | "number" | "date" => {
                        if !self.begin_modal_field() {
                            return;
                        }
                        let current = self.db_cell_string(row, col);
                        if let Some(db) = &mut self.database {
                            db.editing = Some(current);
                            db.edit_sel = None;
                            db.edit_history = FieldHistory::default();
                            self.db_glide.clear();
                            db.editor_spring = Spring::new(0.0, 1.0, 340.0, 30.0);
                        }
                        self.db_touch();
                    }
                    _ => {}
                }
                return;
            }
            Key::Character(s) => {
                let first = s.chars().next().unwrap_or_default();
                let kind = db.schema[col].kind.clone();
                if kind == "select" {
                    let options = db.schema[col].options.clone();
                    if let Some(option) = options.iter().find(|o| {
                        o.to_lowercase()
                            .starts_with(&first.to_lowercase().collect::<String>())
                    }) {
                        let value = option.clone();
                        let row_page = db.rows[row].page_id.clone();
                        let database_id = db.database_id.clone();
                        let property_id = db.schema[col].id.clone();
                        if let Some(storage) = &mut self.storage {
                            let result = storage.set_property(
                                &row_page,
                                &database_id,
                                &property_id,
                                &serde_json::json!(value),
                            );
                            if let Err(e) = result {
                                eprintln!("set_property failed: {e}");
                            }
                        }
                        self.refresh_database_state();
                    }
                } else if matches!(kind.as_str(), "title" | "text" | "number" | "date") {
                    if !self.begin_modal_field() {
                        return;
                    }
                    let original = self.db_cell_string(row, col);
                    if let Some(db) = &mut self.database {
                        if db.editing.is_none() {
                            db.editor_spring = Spring::new(0.0, 1.0, 340.0, 30.0);
                            db.edit_sel = None;
                            db.edit_history = FieldHistory::default();
                            self.db_glide.clear();
                            // Seed undo with the cell's original
                            // content so Ctrl+Z can restore it (the
                            // first typed char is not a separate step).
                            db.edit_history.record(
                                &original,
                                original.len(),
                                None,
                                FieldEditKind::Insert,
                            );
                        }
                        db.editing = Some(s.chars().filter(|c| !c.is_control()).collect());
                    }
                    self.db_touch();
                }
                return;
            }
            _ => {}
        }
        if let Some(db) = &mut self.database {
            db.selected = (row, col);
        }
        self.ensure_cell_visible();
        self.db_touch();
    }
}

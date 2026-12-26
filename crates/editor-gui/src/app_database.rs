//! Database pages: grid state, cell editing, and keyboard handling
//! over the rows/properties stored in the page's `.templ` file.
use super::*;
use crate::app_fields::{feed_field_key, field_ctrl_chord};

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
        let (
            mut selected,
            scroll_x,
            scroll_y,
            editing,
            edit_sel,
            edit_history,
            prev_springs,
            prev_row_count,
            prev_active_view,
        ) = match &self.database {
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
                old.active_view_idx,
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
                0,
            ),
        };
        let views = match &self.storage {
            Some(storage) => storage.list_database_views(&db.id).unwrap_or_default(),
            None => Vec::new(),
        };
        let active_view_idx = if views.is_empty() {
            0
        } else {
            prev_active_view.min(views.len() - 1)
        };
        let (view_kind, view_config) = match views.get(active_view_idx) {
            Some(v) => (v.kind, v.config.clone()),
            None => {
                let mut cfg = templnote_storage::DatabaseViewConfig::default();
                cfg.group_by = db
                    .schema
                    .iter()
                    .find(|p| p.kind == "select" || p.kind == "multi_select")
                    .map(|p| p.id.clone());
                cfg.date_property_id = db
                    .schema
                    .iter()
                    .find(|p| p.kind == "date")
                    .map(|p| p.id.clone());
                (templnote_storage::DatabaseViewKind::Table, cfg)
            }
        };
        let query_res = templnote_storage::query_rows(&db, &rows_data, &view_config);
        let mut rel_ids: Vec<String> = Vec::new();
        for row in &rows_data {
            for prop in &db.schema {
                if prop.kind == "relation"
                    && let Some(arr) = row
                        .properties
                        .get(&prop.id)
                        .and_then(serde_json::Value::as_array)
                {
                    for v in arr {
                        if let Some(id) = v.as_str() {
                            rel_ids.push(id.to_owned());
                        }
                    }
                }
            }
        }
        rel_ids.sort();
        rel_ids.dedup();
        let relation_titles = match &self.storage {
            Some(storage) => storage.resolve_page_titles(&rel_ids).unwrap_or_default(),
            None => HashMap::new(),
        };
        let rows: Vec<DbRow> = rows_data
            .into_iter()
            .map(|row| DbRow {
                page_id: row.page_id,
                title: row.title,
                values: row.properties,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
            .collect();
        let visible_row_indices = query_res.row_indices;
        if !visible_row_indices.is_empty() {
            selected.0 = selected.0.min(visible_row_indices.len() - 1);
        } else {
            selected.0 = 0;
        }
        if !db.schema.is_empty() {
            selected.1 = selected.1.min(db.schema.len() - 1);
        }
        self.db_version_counter += 1;
        let row_count = rows.len();
        // Formatted grid strings in *visible* (filtered+sorted) order,
        // rebuilt only here (refresh): the per-frame view builder clones
        // this Rc instead of reformatting every cell.
        let view_rows: std::rc::Rc<Vec<Vec<String>>> = std::rc::Rc::new(
            visible_row_indices
                .iter()
                .filter_map(|&ri| rows.get(ri))
                .map(|row| {
                    db.schema
                        .iter()
                        .map(|property| {
                            format_db_cell(row, property, &relation_titles)
                        })
                        .collect()
                })
                .collect(),
        );
        let edit_caret = editing.as_deref().map_or(0, str::len);
        self.database = Some(DatabaseState {
            database_id: db.id,
            page_id: db.page_id.clone(),
            schema: db.schema,
            rows,
            visible_row_indices,
            views,
            active_view_idx,
            view_kind,
            view_config,
            groups: query_res.groups,
            calendar: query_res.calendar,
            relation_titles,
            view_rows,
            selected,
            editing,
            edit_sel,
            edit_caret,
            edit_history,
            vim: app_fields::FieldVim::new(false),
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
                target_database_id: None,
            },
            PropertyDef {
                id: "status".into(),
                name: "Status".into(),
                kind: "select".into(),
                options: vec!["Todo".into(), "Doing".into(), "Done".into()],
                target_database_id: None,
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

    /// Creates a new child database page (with default Table/Board/Calendar
    /// views) and returns `(db_page_id, database_id, title)`.
    pub(crate) fn create_database_child_page(
        &mut self,
        title: &str,
    ) -> Option<(String, String, String)> {
        let parent_id = self.page_id.clone()?;
        let schema = vec![
            PropertyDef {
                id: "title".into(),
                name: "Name".into(),
                kind: "title".into(),
                options: vec![],
                target_database_id: None,
            },
            PropertyDef {
                id: "status".into(),
                name: "Status".into(),
                kind: "select".into(),
                options: vec!["Todo".into(), "Doing".into(), "Done".into()],
                target_database_id: None,
            },
            PropertyDef {
                id: "date".into(),
                name: "Date".into(),
                kind: "date".into(),
                options: vec![],
                target_database_id: None,
            },
        ];
        let created = {
            let storage = self.storage.as_mut()?;
            let page = storage.create_child_page(title, &parent_id).ok()?;
            let db = storage
                .create_database(&page.id, title, schema)
                .ok()?;
            let mut board_cfg = templnote_storage::DatabaseViewConfig::default();
            board_cfg.group_by = Some("status".into());
            let _ = storage.create_database_view(
                &db.id,
                "Table",
                templnote_storage::DatabaseViewKind::Table,
                templnote_storage::DatabaseViewConfig::default(),
            );
            let _ = storage.create_database_view(
                &db.id,
                "Board",
                templnote_storage::DatabaseViewKind::Board,
                board_cfg,
            );
            let mut cal_cfg = templnote_storage::DatabaseViewConfig::default();
            cal_cfg.date_property_id = Some("date".into());
            let _ = storage.create_database_view(
                &db.id,
                "Calendar",
                templnote_storage::DatabaseViewKind::Calendar,
                cal_cfg,
            );
            (page.id, db.id, title.to_owned())
        };
        if let Some(file) = self.storage.as_ref().map(|s| s.db_path().to_path_buf()) {
            self.expanded_nodes
                .insert(format!("file:{}", file.display()));
            self.expanded_nodes
                .insert(format!("page:{}:{}", file.display(), parent_id));
            if let Some(index) = &mut self.index {
                let _ = index.refresh_file(&file);
            }
        }
        self.rebuild_library_tree();
        Some(created)
    }

    pub(crate) fn db_cell_string(&self, row: usize, col: usize) -> String {
        let Some(db) = &self.database else {
            return String::new();
        };
        let real_row = db.visible_row_indices.get(row).copied().unwrap_or(row);
        let (Some(row_data), Some(property)) = (db.rows.get(real_row), db.schema.get(col)) else {
            return String::new();
        };
        format_db_cell(row_data, property, &db.relation_titles)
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
        let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
        let (Some(row), Some(property)) = (db.rows.get(real_row), db.schema.get(col_idx)) else {
            return false;
        };
        let row_page = row.page_id.clone();
        let database_id = db.database_id.clone();
        let property_id = property.id.clone();
        let value = match property.kind.as_str() {
            "created_time" | "updated_time" => return false,
            "multi_select" | "relation" => {
                let items: Vec<String> = editing
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                serde_json::json!(items)
            }
            "number" => match editing.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => serde_json::json!(n),
                _ => {
                    eprintln!("Invalid number: {editing}");
                    return false;
                }
            },
            "date" => {
                let trimmed = editing.trim();
                let b = trimmed.as_bytes();
                let valid = b.len() == 10
                    && b[4] == b'-'
                    && b[7] == b'-'
                    && b.iter()
                        .enumerate()
                        .all(|(i, &ch)| i == 4 || i == 7 || ch.is_ascii_digit())
                    && trimmed[5..7]
                        .parse::<u32>()
                        .is_ok_and(|m| (1..=12).contains(&m))
                    && trimmed[8..10]
                        .parse::<u32>()
                        .is_ok_and(|d| (1..=31).contains(&d));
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
            db.edit_caret = 0;
            db.vim.reset(false);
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
        let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
        let (Some(row), Some(property)) = (db.rows.get(real_row), db.schema.get(col_idx)) else {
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
        let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
        let (Some(row), Some(property)) = (db.rows.get(real_row), db.schema.get(col_idx)) else {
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
                    db.edit_caret = 0;
                    db.edit_history = FieldHistory::default();
                    db.vim.reset(false);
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
        let real_row = db
            .visible_row_indices
            .get(db.selected.0)
            .copied()
            .unwrap_or(db.selected.0);
        let Some(row) = db.rows.get(real_row) else {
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
                && let Err(e) = index.refresh_file(&file)
            {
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
            let ctrl = self.modifiers.control_key() || self.modifiers.super_key();
            if ctrl {
                let paste_text = if matches!(&logical_key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
                {
                    single_line(&self.clipboard_text())
                } else {
                    String::new()
                };
                let mut copied: Option<String> = None;
                if matches!(
                    logical_key,
                    Key::Character(_)
                        | Key::Named(
                            NamedKey::Backspace
                                | NamedKey::Delete
                                | NamedKey::ArrowLeft
                                | NamedKey::ArrowRight
                        )
                ) && let Some(db) = &mut self.database
                {
                    field_ctrl_chord(db, logical_key, self.modifiers, &paste_text, &mut copied);
                }
                if let Some(text) = copied {
                    self.set_clipboard_text(&text);
                }
                self.db_touch();
                return;
            }
            match logical_key {
                Key::Named(NamedKey::Enter) => {
                    self.commit_cell_edit();
                }
                Key::Named(NamedKey::Escape) => {
                    let close = self.database.as_mut().is_some_and(app_fields::field_escape);
                    if close && let Some(db) = &mut self.database {
                        db.editing = None;
                        db.edit_sel = None;
                        db.edit_caret = 0;
                        db.vim.reset(false);
                        db.editor_spring.retarget(0.0);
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
                key => {
                    let mut touched = false;
                    if let Some(db) = &mut self.database {
                        let feed = feed_field_key(db, &key, self.modifiers);
                        touched = feed.changed || feed.mode_changed;
                    }
                    if touched {
                        self.db_touch();
                    }
                }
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
                if self.modifiers.control_key() || self.modifiers.super_key() {
                    self.cycle_database_view(!self.modifiers.shift_key());
                    return;
                }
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
                    "title" | "text" | "number" | "date" | "multi_select" | "url" | "relation" => {
                        if !self.begin_modal_field() {
                            return;
                        }
                        let current = self.db_cell_string(row, col);
                        if let Some(db) = &mut self.database {
                            let caret = current.len();
                            db.editing = Some(current);
                            db.edit_sel = None;
                            db.edit_caret = caret;
                            db.edit_history = FieldHistory::default();
                            db.vim.reset(false);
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
                if self.modifiers.alt_key() && s.eq_ignore_ascii_case("s") {
                    self.toggle_database_sort(col);
                    return;
                }
                let first = s.chars().next().unwrap_or_default();
                let kind = db.schema[col].kind.clone();
                let real_row = db.visible_row_indices.get(row).copied().unwrap_or(row);
                if kind == "select" {
                    let options = db.schema[col].options.clone();
                    if let Some(option) = options.iter().find(|o| {
                        o.to_lowercase()
                            .starts_with(&first.to_lowercase().collect::<String>())
                    }) {
                        let value = option.clone();
                        let row_page = db.rows[real_row].page_id.clone();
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
                } else if matches!(
                    kind.as_str(),
                    "title" | "text" | "number" | "date" | "multi_select" | "url" | "relation"
                ) {
                    if !self.begin_modal_field() {
                        return;
                    }
                    let current = self.db_cell_string(row, col);
                    if let Some(db) = &mut self.database {
                        if db.editing.is_none() {
                            db.editor_spring = Spring::new(0.0, 1.0, 340.0, 30.0);
                            db.edit_sel = None;
                            db.edit_caret = current.len();
                            db.edit_history = FieldHistory::default();
                            db.vim.reset(false);
                            self.db_glide.clear();
                        }
                        db.editing = Some(current);
                    }
                    self.handle_database_key(Key::Character(s.clone()));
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

    /// Switches to the next/previous saved view (`Table` / `Board` / `Calendar`).
    pub(crate) fn cycle_database_view(&mut self, forward: bool) {
        let Some(db) = &mut self.database else {
            return;
        };
        if !db.views.is_empty() {
            let len = db.views.len();
            db.active_view_idx = if forward {
                (db.active_view_idx + 1) % len
            } else {
                (db.active_view_idx + len - 1) % len
            };
        } else {
            db.view_kind = match (db.view_kind, forward) {
                (templnote_storage::DatabaseViewKind::Table, true) => {
                    templnote_storage::DatabaseViewKind::Board
                }
                (templnote_storage::DatabaseViewKind::Board, true) => {
                    templnote_storage::DatabaseViewKind::Calendar
                }
                (templnote_storage::DatabaseViewKind::Calendar, true) => {
                    templnote_storage::DatabaseViewKind::Table
                }
                (templnote_storage::DatabaseViewKind::Table, false) => {
                    templnote_storage::DatabaseViewKind::Calendar
                }
                (templnote_storage::DatabaseViewKind::Board, false) => {
                    templnote_storage::DatabaseViewKind::Table
                }
                (templnote_storage::DatabaseViewKind::Calendar, false) => {
                    templnote_storage::DatabaseViewKind::Board
                }
            };
        }
        self.refresh_database_state();
    }

    /// Toggles ascending / descending / cleared sort on the selected column
    /// and persists it to the active saved view if present.
    pub(crate) fn toggle_database_sort(&mut self, col_idx: usize) {
        let Some(db) = &mut self.database else {
            return;
        };
        let Some(prop) = db.schema.get(col_idx) else {
            return;
        };
        let prop_id = prop.id.clone();
        match db.view_config.sorts.iter().position(|s| s.property_id == prop_id) {
            Some(i) if !db.view_config.sorts[i].desc => db.view_config.sorts[i].desc = true,
            Some(i) => {
                db.view_config.sorts.remove(i);
            }
            None => {
                db.view_config.sorts = vec![templnote_storage::PropertySort {
                    property_id: prop_id,
                    desc: false,
                }];
            }
        }
        let view_update = db.views.get(db.active_view_idx).map(|v| {
            (v.id.clone(), v.name.clone(), v.kind, db.view_config.clone())
        });
        if let (Some(storage), Some((id, name, kind, cfg))) = (&mut self.storage, view_update) {
            let _ = storage.update_database_view(&id, &name, kind, &cfg);
        }
        self.refresh_database_state();
    }

    /// Intercepts Backspace/Delete when the cursor is on a `DatabaseView`
    /// block and opens the in-app delete confirmation modal.
    pub(crate) fn try_confirm_delete_database_block(&mut self) -> bool {
        let cur = self.doc.cursor();
        let Some(block) = self.doc.block_at_cursor_path(&cur) else {
            return false;
        };
        if block.kind != BlockKind::DatabaseView {
            return false;
        }
        let db_id = block.database_ref.as_ref().map(|r| r.database_id.clone());
        let db_info = db_id.as_deref().and_then(|id| {
            self.storage
                .as_ref()
                .and_then(|s| s.get_database(id).ok().flatten())
        });
        let label = db_info
            .as_ref()
            .map(|d| d.title.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| block.plain_text());
        self.delete_dialog = Some(PendingDelete::DatabaseBlock {
            db_page_id: db_info.map(|d| d.page_id),
            title: format!("Delete database \"{label}\"?"),
            message: format!(
                "Permanently delete \"{label}\" and all of its rows, properties, views, and contents?"
            ),
        });
        self.request_redraw();
        true
    }

    pub(crate) fn execute_delete_database_block(&mut self, db_page_id: Option<String>) {
        if let Some(page_id) = db_page_id {
            let db_file = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
            if let Some(storage) = &mut self.storage
                && let Err(e) = storage.delete_page(&page_id)
            {
                eprintln!("delete_page (database) failed: {e}");
            }
            if let (Some(index), Some(file)) = (&mut self.index, db_file) {
                let _ = index.refresh_file(&file);
            }
        }
        self.doc.remove_block_at_cursor();
        self.save_pending_blocks(true, Instant::now());
        self.purge_deleted_traces();
        self.rebuild_library_tree();
        self.refresh_inspector();
    }
}

pub(crate) fn format_db_timestamp(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let (y, mo, d, h, mi, _) = templnote_storage::civil_from_unix(ms.div_euclid(1000));
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

pub(crate) fn format_db_cell(
    row: &DbRow,
    property: &PropertyDef,
    relation_titles: &HashMap<String, String>,
) -> String {
    match property.kind.as_str() {
        "title" => row.title.clone(),
        "created_time" => format_db_timestamp(row.created_at),
        "updated_time" => format_db_timestamp(row.updated_at),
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
        "multi_select" => row
            .values
            .get(&property.id)
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        "relation" => row
            .values
            .get(&property.id)
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(|id| relation_titles.get(id).map(String::as_str).unwrap_or(id))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default(),
        _ => match row.values.get(&property.id) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Number(n)) => n.to_string(),
            Some(serde_json::Value::Bool(b)) => b.to_string(),
            _ => String::new(),
        },
    }
}

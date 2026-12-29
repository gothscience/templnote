//! Database pages: grid state, cell editing, and keyboard handling
//! over the rows/properties stored in the page's `.templ` file.
use super::*;
use crate::app_fields::{feed_field_key, field_ctrl_chord};

/// Property kinds offered by the "Add property" popover: `(kind_id, label)`.
pub(crate) const ADD_PROPERTY_KINDS: &[(&str, &str)] = &[
    ("text", "Text"),
    ("number", "Number"),
    ("select", "Select"),
    ("multi_select", "Multi-select"),
    ("status", "Status"),
    ("date", "Date"),
    ("files", "Files & media"),
    ("checkbox", "Checkbox"),
    ("url", "URL"),
    ("phone", "Phone"),
    ("email", "Email"),
    ("auto_id", "ID"),
    ("relation", "Relation"),
    ("created_time", "Created time"),
    ("updated_time", "Last edited"),
];

pub(crate) fn property_kind_label(kind: &str) -> &'static str {
    match kind {
        "title" => "Title",
        "text" => "Text",
        "number" => "Number",
        "select" => "Select",
        "multi_select" => "Multi-select",
        "status" => "Status",
        "date" => "Date",
        "files" => "Files & media",
        "checkbox" => "Checkbox",
        "url" => "URL",
        "phone" => "Phone",
        "email" => "Email",
        "auto_id" => "ID",
        "relation" => "Relation",
        "created_time" => "Created time",
        "updated_time" => "Last edited time",
        _ => "Property",
    }
}

pub(crate) fn property_kind_glyph(kind: &str) -> &'static str {
    match kind {
        "title" => "Aa",
        "text" => "≡",
        "number" => "#",
        "select" => "▾",
        "multi_select" => "⋮",
        "status" => "◔",
        "date" => "◫",
        "files" => "📎",
        "checkbox" => "☐",
        "url" => "↗",
        "phone" => "☎",
        "email" => "@",
        "auto_id" => "№",
        "relation" => "⇄",
        "created_time" | "updated_time" => "◷",
        _ => "•",
    }
}

pub(crate) fn today_ymd() -> (i64, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d, _, _, _) = templnote_storage::civil_from_unix(secs);
    (y, m, d)
}

pub(crate) fn parse_ymd(s: &str) -> Option<(i64, u32, u32)> {
    let t = s.trim();
    let b = t.as_bytes();
    if b.len() >= 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..10]
            .iter()
            .enumerate()
            .all(|(i, &ch)| i == 4 || i == 7 || ch.is_ascii_digit())
    {
        let y = t[0..4].parse::<i64>().ok()?;
        let m = t[5..7].parse::<u32>().ok()?;
        let d = t[8..10].parse::<u32>().ok()?;
        if (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m) {
            return Some((y, m, d));
        }
    }
    None
}

pub(crate) fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub(crate) fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Day of week for a civil date (0 = Sunday .. 6 = Saturday) using Sakamoto's formula.
pub(crate) fn weekday_of(y: i64, m: u32, d: u32) -> u32 {
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let w = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i64).rem_euclid(7);
    w as u32
}

pub(crate) fn month_name_long(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

pub(crate) fn month_name_short(m: u32) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

pub(crate) fn format_date_long(y: i64, m: u32, d: u32) -> String {
    format!("{} {d}, {y}", month_name_long(m))
}

pub(crate) fn format_date_short(y: i64, m: u32, d: u32) -> String {
    format!("{} {d}, {y}", month_name_short(m))
}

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
            self.row_props = None;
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
            self.refresh_row_props_state();
            return;
        };
        self.row_props = None;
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
            prev_col_birth,
            prev_popover,
            prev_hover_anims,
            prev_hovered_row,
            prev_hovered_col_header,
        ) = match &mut self.database {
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
                old.col_birth,
                old.popover.take(),
                std::mem::take(&mut old.hover_anims),
                old.hovered_row,
                old.hovered_col_header,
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
                None,
                None,
                HashMap::new(),
                None,
                None,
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
            col_birth: prev_col_birth,
            popover: prev_popover,
            hover_anims: prev_hover_anims,
            hovered_row: prev_hovered_row,
            hovered_col_header: prev_hovered_col_header,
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
        let schema = vec![PropertyDef {
            id: "title".into(),
            name: "Name".into(),
            kind: "title".into(),
            options: vec![],
            target_database_id: None,
        }];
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

    /// Creates a new child database page (starting with only `Name`
    /// and a default Table view) and returns `(db_page_id, database_id, title)`.
    pub(crate) fn create_database_child_page(
        &mut self,
        title: &str,
    ) -> Option<(String, String, String)> {
        let parent_id = self.page_id.clone()?;
        let schema = vec![PropertyDef {
            id: "title".into(),
            name: "Name".into(),
            kind: "title".into(),
            options: vec![],
            target_database_id: None,
        }];
        let created = {
            let storage = self.storage.as_mut()?;
            let page = storage.create_child_page(title, &parent_id).ok()?;
            let db = storage
                .create_database(&page.id, title, schema)
                .ok()?;
            let _ = storage.create_database_view(
                &db.id,
                "Table",
                templnote_storage::DatabaseViewKind::Table,
                templnote_storage::DatabaseViewConfig::default(),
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
            "created_time" | "updated_time" | "auto_id" | "files" => return false,
            "multi_select" | "relation" => {
                let items: Vec<String> = editing
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                serde_json::json!(items)
            }
            "number" => {
                let trimmed = editing.trim();
                if trimmed.is_empty() {
                    serde_json::json!("")
                } else {
                    match trimmed.parse::<f64>() {
                        Ok(n) if n.is_finite() => serde_json::json!(n),
                        _ => {
                            eprintln!("Invalid number: {editing}");
                            return false;
                        }
                    }
                }
            }
            "phone" => {
                let trimmed = editing.trim();
                let valid = trimmed.is_empty()
                    || trimmed
                        .chars()
                        .all(|c| c.is_ascii_digit() || " +-().".contains(c));
                if !valid {
                    eprintln!("Invalid phone number: {editing}");
                    return false;
                }
                serde_json::json!(trimmed)
            }
            "email" => {
                let trimmed = editing.trim();
                let valid = trimmed.is_empty()
                    || trimmed
                        .split_once('@')
                        .is_some_and(|(l, r)| !l.is_empty() && r.contains('.') && !r.ends_with('.'));
                if !valid {
                    eprintln!("Invalid email: {editing}");
                    return false;
                }
                serde_json::json!(trimmed)
            }
            "date" => {
                let trimmed = editing.trim();
                if trimmed.is_empty() {
                    serde_json::json!("")
                } else if let Some((y, m, d)) = parse_ymd(trimmed) {
                    serde_json::json!(format!("{y:04}-{m:02}-{d:02}"))
                } else {
                    eprintln!("Invalid date (expected YYYY-MM-DD): {editing}");
                    return false;
                }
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
        if property.kind != "select" && property.kind != "status" {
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
        let (page_id, database_id, auto_id_props, next_seq) = match &self.database {
            Some(db) => {
                let ids: Vec<(String, String)> = db
                    .schema
                    .iter()
                    .filter(|p| p.kind == "auto_id")
                    .map(|p| (p.id.clone(), p.name.clone()))
                    .collect();
                let max_existing = db
                    .rows
                    .iter()
                    .flat_map(|r| {
                        ids.iter().filter_map(|(id, _)| {
                            r.values
                                .get(id)
                                .and_then(serde_json::Value::as_str)
                                .and_then(|s| s.rsplit('-').next())
                                .and_then(|n| n.parse::<usize>().ok())
                        })
                    })
                    .max()
                    .unwrap_or(db.rows.len());
                (db.page_id.clone(), db.database_id.clone(), ids, max_existing + 1)
            }
            None => return,
        };
        let created = match &mut self.storage {
            Some(storage) => storage.create_row(&page_id, ""),
            None => return,
        };
        match created {
            Ok(row) => {
                if !auto_id_props.is_empty()
                    && let Some(storage) = &mut self.storage
                {
                    for (prop_id, _) in &auto_id_props {
                        let code = format!("ID-{next_seq}");
                        let _ = storage.set_property(
                            &row.page_id,
                            &database_id,
                            prop_id,
                            &serde_json::json!(code),
                        );
                    }
                }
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

    /// Loads parent-database property metadata when the active page is a row page.
    pub(crate) fn refresh_row_props_state(&mut self) {
        let Some(page_id) = self.page_id.clone() else {
            self.row_props = None;
            return;
        };
        let prev_editing = self
            .row_props
            .as_ref()
            .filter(|rp| rp.row_page_id == page_id)
            .and_then(|rp| rp.editing.clone());
        let prev_hover = self
            .row_props
            .as_ref()
            .filter(|rp| rp.row_page_id == page_id)
            .and_then(|rp| rp.hover_row);
        let loaded = (|| {
            let storage = self.storage.as_ref()?;
            let page = storage.get_page(&page_id).ok().flatten()?;
            let parent_id = page.parent_id?;
            let db = storage.get_database_for_page(&parent_id).ok().flatten()?;
            let rows = storage.list_rows(&parent_id).ok()?;
            let row = rows.into_iter().find(|r| r.page_id == page_id)?;
            let mut rel_ids: Vec<String> = Vec::new();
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
            rel_ids.sort();
            rel_ids.dedup();
            let relation_titles = storage.resolve_page_titles(&rel_ids).unwrap_or_default();
            let schema: Vec<PropertyDef> = db
                .schema
                .into_iter()
                .filter(|p| p.kind != "title")
                .collect();
            let values: HashMap<String, serde_json::Value> = row.properties.into_iter().collect();
            Some(RowPropsState {
                database_id: db.id,
                database_page_id: parent_id,
                row_page_id: page_id,
                schema,
                values,
                created_at: row.created_at,
                updated_at: row.updated_at,
                relation_titles,
                hover_row: prev_hover,
                editing: prev_editing,
            })
        })();
        self.row_props = loaded;
    }

    pub(crate) fn row_props_view(&self) -> Option<RowPropsView> {
        let rp = self.row_props.as_ref()?;
        let row = DbRow {
            page_id: rp.row_page_id.clone(),
            title: self.page_title.clone(),
            values: rp.values.clone().into_iter().collect(),
            created_at: rp.created_at,
            updated_at: rp.updated_at,
        };
        let items = rp
            .schema
            .iter()
            .map(|prop| RowPropItemView {
                name: prop.name.clone(),
                kind: prop.kind.clone(),
                display: format_db_cell(&row, prop, &rp.relation_titles),
            })
            .collect();
        Some(RowPropsView {
            items,
            hover_row: rp.hover_row,
            editing: rp.editing.clone(),
        })
    }

    /// Builds a read-only `RowPropsView` for an inactive split pane holding a
    /// database row page so properties remain visible whether focused or not.
    pub(crate) fn row_props_view_for_page(&self, page_id: Option<&str>) -> Option<RowPropsView> {
        let page_id = page_id?;
        let storage = self.storage.as_ref()?;
        let page = storage.get_page(page_id).ok().flatten()?;
        let parent_id = page.parent_id?;
        let db = storage.get_database_for_page(&parent_id).ok().flatten()?;
        let rows = storage.list_rows(&parent_id).ok()?;
        let r = rows.into_iter().find(|r| r.page_id == page_id)?;
        let row = DbRow {
            page_id: r.page_id,
            title: r.title,
            values: r.properties,
            created_at: r.created_at,
            updated_at: r.updated_at,
        };
        let items = db
            .schema
            .iter()
            .filter(|p| p.kind != "title")
            .map(|prop| RowPropItemView {
                name: prop.name.clone(),
                kind: prop.kind.clone(),
                display: format_db_cell(&row, prop, &HashMap::new()),
            })
            .collect();
        Some(RowPropsView {
            items,
            hover_row: None,
            editing: None,
        })
    }

    /// Builds a live read-only table snapshot for an inactive vertical split pane
    /// holding a database page (so editing a row page updates the table immediately).
    pub(crate) fn inactive_db_view(&self, page_id: Option<&str>) -> Option<InactiveDbView> {
        let page_id = page_id?;
        let storage = self.storage.as_ref()?;
        let db = storage.get_database_for_page(page_id).ok().flatten()?;
        let rows_data = storage.list_rows(page_id).unwrap_or_default();
        let columns: Vec<(String, String)> = db
            .schema
            .iter()
            .map(|p| (p.name.clone(), p.kind.clone()))
            .collect();
        let peek_row_id = self
            .db_peek_pane
            .as_ref()
            .map(|(_, rid)| rid.as_str())
            .or(self.page_id.as_deref());
        let peeked_row_idx = peek_row_id.and_then(|rid| {
            rows_data.iter().position(|r| r.page_id == rid)
        });
        let rows: Vec<Vec<String>> = rows_data
            .iter()
            .map(|r| {
                let row = DbRow {
                    page_id: r.page_id.clone(),
                    title: r.title.clone(),
                    values: r.properties.clone(),
                    created_at: r.created_at,
                    updated_at: r.updated_at,
                };
                db.schema
                    .iter()
                    .map(|p| format_db_cell(&row, p, &HashMap::new()))
                    .collect()
            })
            .collect();
        Some(InactiveDbView {
            columns,
            rows,
            peeked_row_idx,
        })
    }

    pub(crate) fn commit_row_prop_edit(&mut self) -> bool {
        let Some((idx, buf, _)) = self
            .row_props
            .as_ref()
            .and_then(|rp| rp.editing.clone())
        else {
            return true;
        };
        let Some(rp) = self.row_props.as_ref() else {
            return true;
        };
        let Some(prop) = rp.schema.get(idx).cloned() else {
            if let Some(rp) = &mut self.row_props {
                rp.editing = None;
            }
            return true;
        };
        let value = match prop.kind.as_str() {
            "number" => {
                let t = buf.trim();
                if t.is_empty() {
                    serde_json::json!("")
                } else {
                    match t.parse::<f64>() {
                        Ok(n) if n.is_finite() => serde_json::json!(n),
                        _ => return false,
                    }
                }
            }
            "date" => {
                let t = buf.trim();
                if t.is_empty() {
                    serde_json::json!("")
                } else if let Some((y, m, d)) = parse_ymd(t) {
                    serde_json::json!(format!("{y:04}-{m:02}-{d:02}"))
                } else {
                    return false;
                }
            }
            "phone" => {
                let t = buf.trim();
                if t.is_empty() || t.chars().all(|c| c.is_ascii_digit() || " +-().".contains(c)) {
                    serde_json::json!(t)
                } else {
                    return false;
                }
            }
            "email" => {
                let t = buf.trim();
                if t.is_empty()
                    || t.split_once('@')
                        .is_some_and(|(l, r)| !l.is_empty() && r.contains('.') && !r.ends_with('.'))
                {
                    serde_json::json!(t)
                } else {
                    return false;
                }
            }
            "multi_select" | "relation" => serde_json::json!(
                buf.split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            ),
            _ => serde_json::json!(buf),
        };
        let (row_page, db_id, prop_id) = (
            rp.row_page_id.clone(),
            rp.database_id.clone(),
            prop.id.clone(),
        );
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.set_property(&row_page, &db_id, &prop_id, &value)
        {
            eprintln!("Failed to save row property: {e}");
            return false;
        }
        if let Some(rp) = &mut self.row_props {
            rp.editing = None;
        }
        self.refresh_row_props_state();
        true
    }

    pub(crate) fn handle_row_prop_hit(&mut self, hit: RowPropHit) {
        match hit {
            RowPropHit::AddProperty => {
                let Some((db_id, db_page_id)) = self
                    .row_props
                    .as_ref()
                    .map(|rp| (rp.database_id.clone(), rp.database_page_id.clone()))
                else {
                    return;
                };
                let existing_schema = self
                    .storage
                    .as_ref()
                    .and_then(|s| s.get_database_for_page(&db_page_id).ok().flatten())
                    .map(|d| d.schema)
                    .unwrap_or_default();
                let mut schema = existing_schema;
                let mut idx = 1usize;
                let mut prop_id = format!("property_{idx}");
                while schema.iter().any(|p| p.id == prop_id) {
                    idx += 1;
                    prop_id = format!("property_{idx}");
                }
                schema.push(PropertyDef {
                    id: prop_id,
                    name: format!("Property {idx}"),
                    kind: "text".into(),
                    options: vec![],
                    target_database_id: None,
                });
                if let Some(storage) = &mut self.storage {
                    let _ = storage.update_database_schema(&db_id, schema);
                }
                self.refresh_row_props_state();
                self.request_redraw();
            }
            RowPropHit::Value(idx) => {
                if !self.commit_row_prop_edit() {
                    return;
                }
                let info = self.row_props.as_ref().and_then(|rp| {
                    let prop = rp.schema.get(idx)?;
                    Some((
                        rp.row_page_id.clone(),
                        rp.database_id.clone(),
                        prop.clone(),
                        rp.values.get(&prop.id).cloned(),
                    ))
                });
                let Some((row_page, db_id, prop, current_val)) = info else {
                    return;
                };
                match prop.kind.as_str() {
                    "created_time" | "updated_time" | "auto_id" => {}
                    "checkbox" => {
                        let cur = current_val
                            .as_ref()
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        if let Some(storage) = &mut self.storage {
                            let _ = storage.set_property(
                                &row_page,
                                &db_id,
                                &prop.id,
                                &serde_json::json!(!cur),
                            );
                        }
                        self.refresh_row_props_state();
                    }
                    "select" | "status" => {
                        let cur = current_val
                            .as_ref()
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default();
                        let mut opts = vec![String::new()];
                        opts.extend(prop.options.iter().cloned());
                        let pos = opts.iter().position(|o| o == cur).unwrap_or(0);
                        let next = opts[(pos + 1) % opts.len()].clone();
                        if let Some(storage) = &mut self.storage {
                            let _ = storage.set_property(
                                &row_page,
                                &db_id,
                                &prop.id,
                                &serde_json::json!(next),
                            );
                        }
                        self.refresh_row_props_state();
                    }
                    "files" => {
                        if let Some(path) = pick_file_dialog("Attach file", None) {
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.to_string_lossy().into_owned());
                            let mut files: Vec<String> = current_val
                                .as_ref()
                                .and_then(serde_json::Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(serde_json::Value::as_str)
                                        .map(str::to_owned)
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !files.contains(&name) {
                                files.push(name);
                            }
                            if let Some(storage) = &mut self.storage {
                                let _ = storage.set_property(
                                    &row_page,
                                    &db_id,
                                    &prop.id,
                                    &serde_json::json!(files),
                                );
                            }
                            self.refresh_row_props_state();
                        }
                    }
                    _ => {
                        let raw = match &current_val {
                            Some(serde_json::Value::String(s)) => s.clone(),
                            Some(serde_json::Value::Number(n)) => n.to_string(),
                            Some(serde_json::Value::Array(arr)) => arr
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", "),
                            _ => String::new(),
                        };
                        let caret = raw.len();
                        if let Some(rp) = &mut self.row_props {
                            rp.editing = Some((idx, raw, caret));
                        }
                    }
                }
                self.request_redraw();
            }
        }
    }

    pub(crate) fn handle_row_prop_key(&mut self, logical_key: &Key) -> bool {
        if self
            .row_props
            .as_ref()
            .is_none_or(|rp| rp.editing.is_none())
        {
            return false;
        }
        match logical_key {
            Key::Named(NamedKey::Enter) => {
                self.commit_row_prop_edit();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Escape) => {
                if let Some(rp) = &mut self.row_props {
                    rp.editing = None;
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some((_, buf, caret)) =
                    self.row_props.as_mut().and_then(|rp| rp.editing.as_mut())
                {
                    buf.pop();
                    *caret = buf.len();
                }
                self.request_redraw();
                true
            }
            Key::Character(s) if !self.modifiers.control_key() && !self.modifiers.super_key() => {
                if let Some((_, buf, caret)) =
                    self.row_props.as_mut().and_then(|rp| rp.editing.as_mut())
                {
                    buf.push_str(s);
                    *caret = buf.len();
                }
                self.request_redraw();
                true
            }
            _ => true,
        }
    }

    /// Opens or closes the given database row's page in a vertical split pane
    /// (Notion-style side peek). Reuses the existing peek pane when opening a
    /// different row, and focuses the peek pane so typing starts immediately.
    pub(crate) fn toggle_row_side_peek(&mut self, row_idx: usize) {
        let Some(row_page_id) = self.database.as_ref().and_then(|db| {
            let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
            db.rows.get(real_row).map(|r| r.page_id.clone())
        }) else {
            return;
        };
        if let Some((peek_id, open_row_id)) = self.db_peek_pane.clone()
            && self.panes.tree.contains(peek_id)
        {
            if open_row_id == row_page_id {
                if self.panes.active != peek_id {
                    self.pane_focus(peek_id);
                }
                self.pane_close_active();
                self.db_peek_pane = None;
                self.refresh_database_state();
                self.request_redraw();
                return;
            }
            if self.panes.active != peek_id {
                self.pane_focus(peek_id);
            }
            self.switch_to_page(&row_page_id);
            self.db_peek_pane = Some((peek_id, row_page_id));
            self.request_redraw();
            return;
        }
        let old_id = self.panes.active;
        let new_id = self.pane_split(app_panes::SplitOrientation::Vertical);
        if new_id != old_id {
            self.switch_to_page(&row_page_id);
            self.db_peek_pane = Some((new_id, row_page_id));
        } else {
            // Window too narrow to split: open inline as fallback.
            self.switch_to_page(&row_page_id);
        }
        self.request_redraw();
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

    pub(crate) fn open_db_popover(&mut self, kind: DbPopoverKind, anchor_x: f32, anchor_y: f32) {
        let Some(db) = &mut self.database else {
            return;
        };
        if db
            .popover
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.spring.target > 0.5)
        {
            db.popover.as_mut().unwrap().spring.retarget(0.0);
            self.db_touch();
            return;
        }
        let default_name = match kind {
            DbPopoverKind::ColumnMenu(c) => db
                .schema
                .get(c)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let (ty, tm, _) = today_ymd();
        db.popover = Some(DbPopoverState {
            kind,
            anchor_x,
            anchor_y,
            spring: Spring::new(0.0, 1.0, 360.0, 30.0),
            name: default_name,
            options: String::new(),
            selected_kind_idx: 0,
            focused_field: 0,
            hover_idx: None,
            hover_hit: None,
            cal_year: ty,
            cal_month: tm,
            selected_date: None,
        });
        self.database_focused = true;
        self.db_touch();
    }

    pub(crate) fn open_date_picker_popover(
        &mut self,
        row: usize,
        col: usize,
        anchor_x: f32,
        anchor_y: f32,
    ) {
        let Some(db) = &mut self.database else {
            return;
        };
        let kind = DbPopoverKind::DatePicker(row, col);
        if db
            .popover
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.spring.target > 0.5)
        {
            db.popover.as_mut().unwrap().spring.retarget(0.0);
            self.db_touch();
            return;
        }
        let real_row = db.visible_row_indices.get(row).copied().unwrap_or(row);
        let selected_date = db
            .rows
            .get(real_row)
            .zip(db.schema.get(col))
            .and_then(|(r, p)| {
                r.values
                    .get(&p.id)
                    .and_then(serde_json::Value::as_str)
                    .and_then(parse_ymd)
            });
        let (cal_year, cal_month, _) = selected_date.unwrap_or_else(today_ymd);
        db.selected = (row, col);
        db.popover = Some(DbPopoverState {
            kind,
            anchor_x,
            anchor_y,
            spring: Spring::new(0.0, 1.0, 360.0, 30.0),
            name: String::new(),
            options: String::new(),
            selected_kind_idx: 0,
            focused_field: 0,
            hover_idx: None,
            hover_hit: None,
            cal_year,
            cal_month,
            selected_date,
        });
        self.database_focused = true;
        self.db_touch();
    }

    pub(crate) fn set_date_cell_value(
        &mut self,
        row_idx: usize,
        col_idx: usize,
        date: Option<(i64, u32, u32)>,
    ) {
        let target = self.database.as_ref().and_then(|db| {
            let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
            let row = db.rows.get(real_row)?;
            let prop = db.schema.get(col_idx)?;
            Some((row.page_id.clone(), db.database_id.clone(), prop.id.clone()))
        });
        let Some((row_page, db_id, prop_id)) = target else {
            return;
        };
        let val = match date {
            Some((y, m, d)) => serde_json::json!(format!("{y:04}-{m:02}-{d:02}")),
            None => serde_json::json!(""),
        };
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.set_property(&row_page, &db_id, &prop_id, &val)
        {
            eprintln!("Failed to save date property: {e}");
        }
        self.close_db_popover();
        self.refresh_database_state();
    }

    pub(crate) fn pick_files_for_cell(&mut self, row_idx: usize, col_idx: usize) {
        let target = self.database.as_ref().and_then(|db| {
            let real_row = db.visible_row_indices.get(row_idx).copied().unwrap_or(row_idx);
            let row = db.rows.get(real_row)?;
            let prop = db.schema.get(col_idx)?;
            let existing: Vec<String> = row
                .values
                .get(&prop.id)
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            Some((
                row.page_id.clone(),
                db.database_id.clone(),
                prop.id.clone(),
                existing,
            ))
        });
        let Some((row_page, db_id, prop_id, mut files)) = target else {
            return;
        };
        if let Some(path) = pick_file_dialog("Attach file", None) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            if !files.contains(&name) {
                files.push(name);
            }
            if let Some(storage) = &mut self.storage
                && let Err(e) =
                    storage.set_property(&row_page, &db_id, &prop_id, &serde_json::json!(files))
            {
                eprintln!("Failed to save files property: {e}");
            }
            self.refresh_database_state();
        }
    }

    pub(crate) fn close_db_popover(&mut self) {
        if let Some(db) = &mut self.database
            && let Some(pop) = &mut db.popover
        {
            pop.spring.retarget(0.0);
        }
        self.db_touch();
    }

    pub(crate) fn add_database_property(
        &mut self,
        raw_name: &str,
        kind: &str,
        raw_options: &str,
    ) -> bool {
        let (database_id, mut schema) = match &self.database {
            Some(db) => (db.database_id.clone(), db.schema.clone()),
            None => return false,
        };
        let label = if raw_name.trim().is_empty() {
            property_kind_label(kind).to_owned()
        } else {
            raw_name.trim().to_owned()
        };
        let base_id: String = label
            .to_ascii_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect::<String>()
            .trim_matches('_')
            .to_owned();
        let base_id = if base_id.is_empty() {
            kind.to_owned()
        } else {
            base_id
        };
        let mut prop_id = base_id.clone();
        let mut suffix = 2usize;
        while schema.iter().any(|p| p.id == prop_id) {
            prop_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        let options: Vec<String> = if matches!(kind, "select" | "multi_select") {
            let parsed: Vec<String> = raw_options
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            if parsed.is_empty() {
                vec!["Todo".into(), "Doing".into(), "Done".into()]
            } else {
                parsed
            }
        } else if kind == "status" {
            vec!["Not started".into(), "In progress".into(), "Done".into()]
        } else {
            Vec::new()
        };
        let new_col_idx = schema.len();
        schema.push(PropertyDef {
            id: prop_id,
            name: label,
            kind: kind.to_owned(),
            options,
            target_database_id: None,
        });
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.update_database_schema(&database_id, schema)
        {
            eprintln!("update_database_schema failed: {e}");
            return false;
        }
        self.refresh_database_state();
        if let Some(db) = &mut self.database {
            db.col_birth = Some((Instant::now(), new_col_idx));
            db.popover = None;
        }
        self.db_touch();
        true
    }

    pub(crate) fn delete_database_property(&mut self, col_idx: usize) {
        let (database_id, mut schema) = match &self.database {
            Some(db) => (db.database_id.clone(), db.schema.clone()),
            None => return,
        };
        let Some(prop) = schema.get(col_idx) else {
            return;
        };
        if prop.kind == "title" {
            return;
        }
        let removed_id = prop.id.clone();
        schema.remove(col_idx);
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.update_database_schema(&database_id, schema)
        {
            eprintln!("update_database_schema (delete) failed: {e}");
            return;
        }
        if let Some(db) = &mut self.database {
            db.view_config.sorts.retain(|s| s.property_id != removed_id);
            db.view_config
                .filters
                .retain(|f| f.property_id != removed_id);
            db.popover = None;
        }
        self.refresh_database_state();
    }

    pub(crate) fn switch_database_view_kind(&mut self, kind: templnote_storage::DatabaseViewKind) {
        let mut save_view = None;
        if let Some(db) = &mut self.database {
            db.view_kind = kind;
            if let Some(idx) = db.views.iter().position(|v| v.kind == kind) {
                db.active_view_idx = idx;
            } else {
                let name = match kind {
                    templnote_storage::DatabaseViewKind::Table => "Table",
                    templnote_storage::DatabaseViewKind::Board => "Board",
                    templnote_storage::DatabaseViewKind::Calendar => "Calendar",
                };
                let mut cfg = db.view_config.clone();
                if kind == templnote_storage::DatabaseViewKind::Board && cfg.group_by.is_none() {
                    cfg.group_by = db
                        .schema
                        .iter()
                        .find(|p| p.kind == "select" || p.kind == "multi_select")
                        .map(|p| p.id.clone());
                }
                if kind == templnote_storage::DatabaseViewKind::Calendar
                    && cfg.date_property_id.is_none()
                {
                    cfg.date_property_id = db
                        .schema
                        .iter()
                        .find(|p| p.kind == "date")
                        .map(|p| p.id.clone());
                }
                save_view = Some((db.database_id.clone(), name.to_owned(), kind, cfg));
            }
            db.popover = None;
        }
        if let (Some(storage), Some((db_id, name, vkind, cfg))) = (&mut self.storage, save_view)
            && storage
                .create_database_view(&db_id, &name, vkind, cfg)
                .is_ok()
        {
            let views_len = self
                .database
                .as_ref()
                .map(|d| d.views.len())
                .unwrap_or(0);
            if let Some(db) = &mut self.database {
                db.active_view_idx = views_len;
            }
        }
        self.refresh_database_state();
    }

    pub(crate) fn handle_db_popover_key(&mut self, logical_key: Key) -> bool {
        let Some(kind) = self
            .database
            .as_ref()
            .and_then(|db| db.popover.as_ref())
            .map(|p| p.kind)
        else {
            return false;
        };
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_db_popover();
                return true;
            }
            Key::Named(NamedKey::Tab) if kind == DbPopoverKind::AddProperty => {
                if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                    let selected_kind = ADD_PROPERTY_KINDS
                        .get(pop.selected_kind_idx)
                        .map(|(k, _)| *k)
                        .unwrap_or("text");
                    if matches!(selected_kind, "select" | "multi_select") {
                        pop.focused_field = (pop.focused_field + 1) % 2;
                    }
                }
                self.db_touch();
                return true;
            }
            Key::Named(NamedKey::ArrowDown) if kind == DbPopoverKind::AddProperty => {
                if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                    pop.selected_kind_idx = (pop.selected_kind_idx + 1) % ADD_PROPERTY_KINDS.len();
                }
                self.db_touch();
                return true;
            }
            Key::Named(NamedKey::ArrowUp) if kind == DbPopoverKind::AddProperty => {
                if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                    pop.selected_kind_idx =
                        (pop.selected_kind_idx + ADD_PROPERTY_KINDS.len() - 1)
                            % ADD_PROPERTY_KINDS.len();
                }
                self.db_touch();
                return true;
            }
            Key::Named(NamedKey::Enter) if kind == DbPopoverKind::AddProperty => {
                let (name, prop_kind, options) = match self
                    .database
                    .as_ref()
                    .and_then(|d| d.popover.as_ref())
                {
                    Some(pop) => (
                        pop.name.clone(),
                        ADD_PROPERTY_KINDS
                            .get(pop.selected_kind_idx)
                            .map(|(k, _)| *k)
                            .unwrap_or("text"),
                        pop.options.clone(),
                    ),
                    None => return true,
                };
                self.add_database_property(&name, prop_kind, &options);
                return true;
            }
            Key::Named(NamedKey::Backspace) if kind == DbPopoverKind::AddProperty => {
                if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                    if pop.focused_field == 1 {
                        pop.options.pop();
                    } else {
                        pop.name.pop();
                    }
                }
                self.db_touch();
                return true;
            }
            Key::Character(s) if kind == DbPopoverKind::AddProperty => {
                if !self.modifiers.control_key() && !self.modifiers.super_key() {
                    if let Some(pop) = self.database.as_mut().and_then(|d| d.popover.as_mut()) {
                        let target = if pop.focused_field == 1 {
                            &mut pop.options
                        } else {
                            &mut pop.name
                        };
                        if target.chars().count() < 64 {
                            target.push_str(&s);
                        }
                    }
                    self.db_touch();
                    return true;
                }
            }
            _ => {}
        }
        true
    }

    pub(crate) fn handle_database_key(&mut self, logical_key: Key) {
        if self
            .database
            .as_ref()
            .is_some_and(|db| db.popover.as_ref().is_some_and(|p| p.spring.target > 0.5))
        {
            self.handle_db_popover_key(logical_key);
            return;
        }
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
                    "select" | "status" => self.cycle_select_cell(),
                    "files" => self.pick_files_for_cell(row, col),
                    "date" => {
                        let col_x: f32 = db
                            .schema
                            .iter()
                            .enumerate()
                            .take(col)
                            .map(|(i, _)| if i == 0 { DB_FIRST_COL_W } else { DB_COL_W })
                            .sum();
                        let ax = 80.0 + col_x - db.scroll_x;
                        let ay = 200.0 + (row as f32 + 1.0) * DB_ROW_H - db.scroll_y;
                        self.open_date_picker_popover(row, col, ax, ay);
                    }
                    "title" | "text" | "number" | "multi_select" | "url" | "phone" | "email"
                    | "relation" => {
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
                    "title" | "text" | "number" | "multi_select" | "url" | "phone" | "email"
                        | "relation"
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

    /// Refreshes the database id -> hosting page id map used by the
    /// renderer to turn database button blocks into clickable/hoverable
    /// links to their database page.
    pub(crate) fn refresh_database_page_ids(&mut self) {
        let map: HashMap<String, String> = self
            .storage
            .as_ref()
            .and_then(|s| s.list_databases().ok())
            .map(|dbs| {
                dbs.into_iter()
                    .map(|db| (db.id, db.page_id))
                    .collect()
            })
            .unwrap_or_default();
        self.database_page_ids = map;
    }

    /// Intercepts Backspace/Delete on a `DatabaseView` button block
    /// (at `path`, or at the cursor when `None`) and opens the
    /// in-app delete confirmation modal.
    pub(crate) fn try_confirm_delete_database_block(&mut self) -> bool {
        let path = self.doc.cursor();
        self.try_confirm_delete_database_block_at(path)
    }

    /// If the current multi-block selection contains a database
    /// button, opens its delete confirmation dialog instead of
    /// letting bulk deletion remove the button silently.
    pub(crate) fn try_confirm_delete_selected_database_block(&mut self) -> bool {
        let Some(path) = self.doc.selected_block_paths().into_iter().find(|p| {
            self.doc
                .block_at_cursor_path(p)
                .is_some_and(|b| b.kind == BlockKind::DatabaseView)
        }) else {
            return false;
        };
        self.try_confirm_delete_database_block_at(path)
    }

    pub(crate) fn try_confirm_delete_database_block_at(&mut self, path: Cursor) -> bool {
        let Some(block) = self.doc.block_at_cursor_path(&path) else {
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
            block_path: path,
            title: format!("Delete database \"{label}\"?"),
            message: format!(
                "Permanently delete \"{label}\" and all of its rows, properties, views, and contents?"
            ),
        });
        self.request_redraw();
        true
    }

    pub(crate) fn execute_delete_database_block(
        &mut self,
        db_page_id: Option<String>,
        block_path: Option<Cursor>,
    ) {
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
        if let Some(path) = block_path {
            self.doc.place_cursor(path, false);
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
        "date" => row
            .values
            .get(&property.id)
            .and_then(serde_json::Value::as_str)
            .and_then(parse_ymd)
            .map(|(y, m, d)| format_date_long(y, m, d))
            .unwrap_or_default(),
        "files" | "multi_select" => row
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

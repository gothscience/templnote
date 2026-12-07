//! View-model builders: translate app state into the plain-data
//! views the renderer draws each frame.
use super::*;

impl App {
    pub(crate) fn sidebar_view(&mut self) -> SidebarView {
        if !self.left_panel.open && self.left_panel_anim.is_none() {
            return SidebarView {
                open: false,
                width: 0.0,
                focused: false,
                version: 0,
                selected_y: None,
                rows: Vec::new(),
            };
        }
        let mut rows = match self.left_panel.item {
            Some(PanelItem::FileExplorer) => self.visible_tree_rows(self.sidebar_scroll),
            Some(PanelItem::Outline) => self.outline_rows(self.sidebar_scroll),
            None => self.assign_rows(PanelSide::Left),
        };
        let width = self.effective_panel_width(PanelSide::Left);
        let (mx, my) = self.logical_mouse_pos();
        mark_row_hover(&mut rows, mx, my, width);
        // Two-way per-row hover springs: enter springs to 1, leave
        // springs back to 0 (velocity preserved on retarget).
        for row in rows.iter_mut() {
            if self.left_hover_anims.contains_key(&row.node_id) || row.hovered {
                let spring = self
                    .left_hover_anims
                    .entry(row.node_id.clone())
                    .or_insert_with(|| Spring::new(0.0, 0.0, 300.0, 30.0));
                spring.retarget(if row.hovered { 1.0 } else { 0.0 });
                row.hover_p = spring.value.clamp(0.0, 1.0);
            }
        }
        let hover_idx = rows
            .iter()
            .position(|row| row.hovered)
            .map(|i| i + 1)
            .unwrap_or(0);
        if let Some(y) = rows.iter().find(|row| row.selected).map(|row| row.y) {
            match &mut self.left_sel_spring {
                Some(spring) => spring.retarget(y),
                None => self.left_sel_spring = Some(Spring::new(y, y, 300.0, 26.0)),
            }
        }
        let sel_q = self
            .left_sel_spring
            .as_ref()
            .map_or(0, |spring| (spring.value * 2.0).round() as i64 as u64);
        // Fold accordion progress into the version so the cached
        // scene re-renders while rows are animating (not frozen).
        let anim_q = rows.iter().fold(0u64, |acc, row| {
            acc.wrapping_mul(1_000_003)
                ^ ((row.alpha.clamp(0.0, 1.0) * 255.0).round() as u64)
                ^ (((row.y_offset * 2.0).round() as i64 as u64) << 16)
                ^ (((row.hover_p.clamp(0.0, 1.0) * 255.0).round() as u64) << 24)
        });
        SidebarView {
            open: true,
            width,
            focused: self.panel_focus == PanelFocus::Left,
            version: ((self.sidebar_version * 1024 + hover_idx as u64) ^ (sel_q << 48))
                ^ anim_q.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            selected_y: self.left_sel_spring.as_ref().map(|spring| spring.value),
            rows,
        }
    }

    pub(crate) fn right_panel_view(&mut self) -> RightPanelView {
        if !self.right_panel.open && self.right_panel_anim.is_none() {
            return RightPanelView {
                open: false,
                width: 0.0,
                focused: false,
                version: 0,
                selected_y: None,
                rows: Vec::new(),
            };
        }
        let mut rows = match self.right_panel.item {
            Some(PanelItem::FileExplorer) => self.visible_tree_rows(self.right_scroll),
            Some(PanelItem::Outline) => self.outline_rows(self.right_scroll),
            None => self.assign_rows(PanelSide::Right),
        };
        let width = self.effective_panel_width(PanelSide::Right);
        let (mx, my) = self.logical_mouse_pos();
        // Right panel occupies [logical_width - width, logical_width].
        let rel_x = mx - (self.logical_window_width() - width);
        mark_row_hover(&mut rows, rel_x, my, width);
        for row in rows.iter_mut() {
            if self.right_hover_anims.contains_key(&row.node_id) || row.hovered {
                let spring = self
                    .right_hover_anims
                    .entry(row.node_id.clone())
                    .or_insert_with(|| Spring::new(0.0, 0.0, 300.0, 30.0));
                spring.retarget(if row.hovered { 1.0 } else { 0.0 });
                row.hover_p = spring.value.clamp(0.0, 1.0);
            }
        }
        let hover_idx = rows
            .iter()
            .position(|row| row.hovered)
            .map(|i| i + 1)
            .unwrap_or(0);
        if let Some(y) = rows.iter().find(|row| row.selected).map(|row| row.y) {
            match &mut self.right_sel_spring {
                Some(spring) => spring.retarget(y),
                None => self.right_sel_spring = Some(Spring::new(y, y, 300.0, 26.0)),
            }
        }
        let sel_q = self
            .right_sel_spring
            .as_ref()
            .map_or(0, |spring| (spring.value * 2.0).round() as i64 as u64);
        let anim_q = rows.iter().fold(0u64, |acc, row| {
            acc.wrapping_mul(1_000_003)
                ^ ((row.alpha.clamp(0.0, 1.0) * 255.0).round() as u64)
                ^ (((row.y_offset * 2.0).round() as i64 as u64) << 16)
                ^ (((row.hover_p.clamp(0.0, 1.0) * 255.0).round() as u64) << 24)
        });
        RightPanelView {
            open: true,
            width,
            focused: self.panel_focus == PanelFocus::Right,
            version: ((self.right_version * 1024 + hover_idx as u64) ^ (sel_q << 48))
                ^ anim_q.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            selected_y: self.right_sel_spring.as_ref().map(|spring| spring.value),
            rows,
        }
    }

    pub(crate) fn switcher_view(&mut self) -> Option<SwitcherView> {
        let sw = self.switcher.as_ref()?;
        let end = (sw.start + 8).min(sw.results.len());
        let rows = sw.results[sw.start..end]
            .iter()
            .map(|hit| {
                if hit.snippet.is_empty() {
                    hit.title.clone()
                } else {
                    let snippet: String = hit
                        .snippet
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(56)
                        .collect();
                    format!("{} — {}", hit.title, snippet.trim())
                }
            })
            .collect();
        let (alpha, y_offset) = (sw.alpha_spring.value.clamp(0.0, 1.0), sw.y_spring.value);
        let query = sw.query.clone();
        let selected = sw.selected.saturating_sub(sw.start);
        let base_version = sw.version;
        let (sel_y, version) = {
            let sw = self.switcher.as_mut()?;
            sw.sel_spring.retarget(sw.selected as f32);
            let sel_y = sw.sel_spring.value - sw.start as f32;
            let version =
                base_version ^ (((sw.sel_spring.value * 10.0).round() as i64 as u64) << 32);
            (sel_y, version)
        };
        Some(SwitcherView {
            alpha,
            y_offset,
            query,
            rows,
            selected,
            sel_y,
            version,
        })
    }

    pub(crate) fn database_view(&mut self) -> Option<DatabaseView> {
        let db = self.database.as_ref()?;
        let columns = db.schema.iter().map(|p| p.name.clone()).collect();
        let rows = db
            .rows
            .iter()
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
                                "☑".to_owned()
                            } else {
                                "☐".to_owned()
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
            .collect();
        let selected = db.selected;
        let editing = db.editing.clone();
        let scroll_x = db.scroll_x;
        let scroll_y = db.scroll_y;
        let (sel_col_frac, sel_row_frac, editor_alpha, new_row, version) = {
            let db = self.database.as_mut()?;
            db.sel_col_spring.retarget(db.selected.1 as f32);
            db.sel_row_spring.retarget(db.selected.0 as f32);
            let editor_alpha = db.editor_spring.value.clamp(0.0, 1.0);
            let new_row = db.row_birth.and_then(|(at, idx)| {
                let e = at.elapsed().as_secs_f32();
                if e < 0.2 && idx < db.rows.len() {
                    let p = ease_out_cubic(e / 0.2);
                    Some((idx, p, (1.0 - p) * 6.0))
                } else {
                    None
                }
            });
            let version = db.version
                ^ (((db.sel_row_spring.value * 10.0).round() as i64 as u64) << 32)
                ^ (((db.sel_col_spring.value * 10.0).round() as i64 as u64) << 48);
            (
                db.sel_col_spring.value,
                db.sel_row_spring.value,
                editor_alpha,
                new_row,
                version,
            )
        };
        Some(DatabaseView {
            columns,
            rows,
            selected,
            editing,
            scroll_x,
            scroll_y,
            version,
            sel_col_frac,
            sel_row_frac,
            editor_alpha,
            new_row,
        })
    }

    pub(crate) fn status_view(&mut self) -> StatusView {
        let revision = self.doc.revision();
        // Word/char counts are recomputed at most every 200ms (and
        // without allocating per-block strings): revision changes on
        // every keystroke, so an unthrottled recount is O(doc) per key.
        let (words, chars) = match self.status_counts {
            Some((rev, w, c, at))
                if rev == revision || at.elapsed() < Duration::from_millis(200) =>
            {
                (w, c)
            }
            _ => {
                let mut w = 0usize;
                let mut c = 0usize;
                for block in self.doc.blocks() {
                    let mut in_word = false;
                    for span in &block.content {
                        c += span.text.chars().count();
                        for ch in span.text.chars() {
                            if ch.is_whitespace() {
                                in_word = false;
                            } else if !in_word {
                                in_word = true;
                                w += 1;
                            }
                        }
                    }
                }
                self.status_counts = Some((revision, w, c, Instant::now()));
                (w, c)
            }
        };
        let cursor = self.doc.cursor();
        let block = &self.doc.blocks()[cursor.block_index];
        let kind_label = match block.kind {
            BlockKind::Paragraph => "Paragraph".to_string(),
            BlockKind::Heading1 => "Heading 1".to_string(),
            BlockKind::Heading2 => "Heading 2".to_string(),
            BlockKind::Heading3 => "Heading 3".to_string(),
            BlockKind::Heading4 => "Heading 4".to_string(),
            BlockKind::Heading5 => "Heading 5".to_string(),
            BlockKind::Heading6 => "Heading 6".to_string(),
            BlockKind::BulletList => "Bulleted list".to_string(),
            BlockKind::NumberedList => "Numbered list".to_string(),
            BlockKind::Todo => "To-do".to_string(),
            BlockKind::Quote => "Quote".to_string(),
            BlockKind::Callout => "Callout".to_string(),
            BlockKind::Code => match &block.language {
                Some(lang) => format!("Code · {lang}"),
                None => "Code".to_string(),
            },
            BlockKind::Divider => "Divider".to_string(),
            BlockKind::Image => "Image".to_string(),
            BlockKind::Audio => "Audio".to_string(),
            BlockKind::Video => "Video".to_string(),
            BlockKind::File => "File".to_string(),
            BlockKind::Table => "Table".to_string(),
            BlockKind::Math => "Math".to_string(),
            BlockKind::Diagram => "Diagram".to_string(),
            BlockKind::Footnote => "Footnote".to_string(),
            BlockKind::Toggle => "Toggle".to_string(),
        };
        StatusView {
            left: format!("{words} words · {chars} characters · {kind_label}"),
            right: format!("{}%", (self.zoom * 100.0).round() as i32),
            version: revision.wrapping_mul(1_000_003)
                ^ ((cursor.block_index as u64) << 32)
                ^ ((self.zoom * 1000.0) as u64)
                ^ ((self.settings_open as u64) << 40),
            settings_open: self.settings_open,
        }
    }

    /// Settings popup rows: (label, current value).
    pub(crate) fn settings_rows(&self) -> Vec<(String, String)> {
        let (background_value, wallpaper_value) =
            if let Some(path) = self.background.strip_prefix("wallpaper:") {
                let raw_name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Custom".to_string());
                let name = if raw_name.chars().count() > 26 {
                    let skip = raw_name.chars().count() - 25;
                    format!(
                        "\u{2026}{}",
                        raw_name.chars().skip(skip).collect::<String>()
                    )
                } else {
                    raw_name
                };
                ("Wallpaper active".to_string(), name)
            } else {
                let value = match self.background.as_str() {
                    "gradient:0" => "Gradient · Dusk".to_string(),
                    "gradient:1" => "Gradient · Aurora".to_string(),
                    "gradient:2" => "Gradient · Ocean".to_string(),
                    "gradient:3" => "Gradient · Ember".to_string(),
                    _ => "None".to_string(),
                };
                (value, "None".to_string())
            };
        vec![
            (
                "Zoom".to_string(),
                format!("{}%", (self.zoom * 100.0).round() as i32),
            ),
            (
                "Left panel".to_string(),
                if self.left_panel.open {
                    "Open".to_string()
                } else {
                    "Closed".to_string()
                },
            ),
            (
                "Right panel".to_string(),
                if self.right_panel.open {
                    "Open".to_string()
                } else {
                    "Closed".to_string()
                },
            ),
            ("Editor font".to_string(), self.editor_font.clone()),
            ("UI font".to_string(), self.ui_font.clone()),
            ("Code font".to_string(), self.code_font.clone()),
            ("Window size".to_string(), "Reset to default".to_string()),
            (
                "Snow theme (3D)".to_string(),
                if self.snow_theme {
                    "On".to_string()
                } else {
                    "Off".to_string()
                },
            ),
            ("Background".to_string(), background_value),
            ("Wallpaper".to_string(), wallpaper_value),
            (
                "Blur".to_string(),
                format!("{}%", (self.backdrop_blur * 100.0).round() as i32),
            ),
        ]
    }

    pub(crate) fn settings_view(&mut self) -> Option<SettingsView> {
        // Two-way: while the close animation runs (alpha spring
        // heading to 0), the page stays visible fading out.
        let closing_settled = self
            .settings_alpha_spring
            .as_ref()
            .is_none_or(|spring| spring.target == 0.0 && spring.settled(0.001));
        if !self.settings_open && closing_settled {
            self.settings_alpha_spring = None;
            self.settings_y_spring = None;
            return None;
        }
        let rows = self.settings_rows();
        let selected = self.settings_selected.min(rows.len() - 1);
        let mut version = ((self.zoom * 1000.0) as u64)
            ^ ((self.left_panel.open as u64) << 32)
            ^ ((self.right_panel.open as u64) << 33)
            ^ ((selected as u64) << 40);
        version ^= (self.snow_theme as u64) << 36;
        version ^= self.background_version.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        version ^= ((self.backdrop_blur * 100.0).round() as u64) << 24;
        if let Some(dd) = &mut self.font_dropdown {
            dd.sel_spring.retarget(dd.selected as f32);
        }
        let dropdown = self.font_dropdown.as_ref().map(|dd| {
            version ^= (dd.selected as u64) << 48
                ^ ((dd.scroll as u64) << 52)
                ^ ((dd.options.len() as u64) << 20)
                ^ (dd.category as u64) << 58;
            let start = dd.scroll.min(dd.options.len());
            let end = (start + 8).min(dd.options.len());
            version ^= ((dd.sel_spring.value * 10.0).round() as i64 as u64) << 16;
            FontDropdownView {
                row_index: match dd.category {
                    FontCategory::Editor => 3,
                    FontCategory::Ui => 4,
                    FontCategory::Code => 5,
                },
                options: dd.options[start..end].to_vec(),
                selected_in_window: dd.selected.saturating_sub(start),
                sel_y: dd.sel_spring.value - start as f32,
                alpha: dd.alpha_spring.value.clamp(0.0, 1.0),
                grow: dd.grow_spring.value,
            }
        });
        match &mut self.settings_sel_spring {
            Some(spring) => spring.retarget(selected as f32),
            None => {
                self.settings_sel_spring =
                    Some(Spring::new(selected as f32, selected as f32, 300.0, 28.0));
            }
        }
        let sel_y = self.settings_sel_spring.as_ref().map_or(0.0, |s| s.value);
        version ^= ((sel_y * 10.0).round() as i64 as u64) << 8;
        let (alpha, y_offset) = (
            self.settings_alpha_spring
                .as_ref()
                .map_or(1.0, |s| s.value.clamp(0.0, 1.0)),
            self.settings_y_spring.as_ref().map_or(0.0, |s| s.value),
        );
        let blur = Some((rows.len() - 1, self.backdrop_blur));
        Some(SettingsView {
            rows,
            selected,
            sel_y,
            version,
            dropdown,
            blur,
            alpha,
            y_offset,
        })
    }

    /// Builds the emoji picker view (visible window of results).
    pub(crate) fn emoji_view(&mut self) -> Option<EmojiView> {
        let picker = self.emoji_picker.as_ref()?;
        let start = picker.scroll_row * EMOJI_COLS;
        let end = (start + EMOJI_COLS * EMOJI_VISIBLE_ROWS).min(picker.results.len());
        let cells: Vec<String> = if start < end {
            picker.results[start..end]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let (alpha, y_offset) = (
            picker.alpha_spring.value.clamp(0.0, 1.0),
            picker.y_spring.value,
        );
        let query = picker.query.clone();
        let base_version = picker.version;
        let (sel_frac, version) = {
            let picker = self.emoji_picker.as_mut()?;
            picker.sel_spring.retarget(picker.selected as f32);
            let sel_frac = picker.sel_spring.value - start as f32;
            let version =
                base_version ^ (((picker.sel_spring.value * 10.0).round() as i64 as u64) << 32);
            (sel_frac, version)
        };
        Some(EmojiView {
            alpha,
            y_offset,
            query,
            sel_frac,
            cells,
            version,
        })
    }

    /// Saves the current page's caret + scroll for later restoration.
    pub(crate) fn toolbar_view(&self) -> ToolbarView {
        ToolbarView {
            left_open: self.left_panel.open,
            right_open: self.right_panel.open,
            can_back: !self.history_back.is_empty(),
            can_forward: !self.history_forward.is_empty(),
            version: self.toolbar_version,
        }
    }

    pub(crate) fn slash_view(&mut self) -> Option<renderer::SlashView> {
        let state = self.slash_menu.as_ref()?;
        let filtered = slash_filtered_commands(&state.query);
        let end = (state.start + 8).min(filtered.len());
        let rows: Vec<String> = if filtered.is_empty() {
            vec!["No matching commands".to_owned()]
        } else {
            filtered[state.start..end]
                .iter()
                .map(|&i| SLASH_COMMANDS[i].name.to_owned())
                .collect()
        };
        let (alpha, y_offset) = (
            state.alpha_spring.value.clamp(0.0, 1.0),
            state.y_spring.value,
        );
        let query = state.query.clone();
        let selected = state.selected.saturating_sub(state.start);
        let base_version = state.version;
        let (sel_y, version) = {
            let state = self.slash_menu.as_mut()?;
            state.sel_spring.retarget(state.selected as f32);
            let sel_y = state.sel_spring.value - state.start as f32;
            let version =
                base_version ^ (((state.sel_spring.value * 10.0).round() as i64 as u64) << 32);
            (sel_y, version)
        };
        Some(renderer::SlashView {
            alpha,
            y_offset,
            query,
            rows,
            selected,
            sel_y,
            version,
        })
    }
}

/// Marks the row under the mouse (panel-relative x) as hovered.
fn mark_row_hover(rows: &mut [SidebarRowView], mx: f32, my: f32, panel_w: f32) {
    for row in rows.iter_mut() {
        row.hovered = mx >= 0.0 && mx < panel_w && my >= row.y && my < row.y + SIDEBAR_ROW_H;
        if row.hovered {
            break;
        }
    }
}

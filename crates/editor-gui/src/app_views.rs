//! View-model builders: translate app state into the plain-data
//! views the renderer draws each frame.
use super::*;

impl App {
    pub(crate) fn sidebar_view(&self) -> SidebarView {
        if !self.left_panel.open {
            return SidebarView {
                open: false,
                width: 0.0,
                focused: false,
                version: 0,
                rows: Vec::new(),
            };
        }
        let rows = match self.left_panel.item {
            Some(PanelItem::FileExplorer) => self.visible_tree_rows(self.sidebar_scroll),
            Some(PanelItem::Outline) => self.outline_rows(self.sidebar_scroll),
            None => self.assign_rows(PanelSide::Left),
        };
        SidebarView {
            open: true,
            width: self.effective_panel_width(PanelSide::Left),
            focused: self.panel_focus == PanelFocus::Left,
            version: self.sidebar_version,
            rows,
        }
    }

    pub(crate) fn right_panel_view(&self) -> RightPanelView {
        if !self.right_panel.open {
            return RightPanelView {
                open: false,
                width: 0.0,
                focused: false,
                version: 0,
                rows: Vec::new(),
            };
        }
        let rows = match self.right_panel.item {
            Some(PanelItem::FileExplorer) => self.visible_tree_rows(self.right_scroll),
            Some(PanelItem::Outline) => self.outline_rows(self.right_scroll),
            None => self.assign_rows(PanelSide::Right),
        };
        RightPanelView {
            open: true,
            width: self.effective_panel_width(PanelSide::Right),
            focused: self.panel_focus == PanelFocus::Right,
            version: self.right_version,
            rows,
        }
    }

    pub(crate) fn switcher_view(&self) -> Option<SwitcherView> {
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
        Some(SwitcherView {
            query: sw.query.clone(),
            rows,
            selected: sw.selected.saturating_sub(sw.start),
            version: sw.version,
        })
    }

    pub(crate) fn database_view(&self) -> Option<DatabaseView> {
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
        Some(DatabaseView {
            columns,
            rows,
            selected: db.selected,
            editing: db.editing.clone(),
            scroll_x: db.scroll_x,
            scroll_y: db.scroll_y,
            version: db.version,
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
        };
        StatusView {
            left: format!("{words} words · {chars} characters · {kind_label}"),
            right: format!("{}%", (self.zoom * 100.0).round() as i32),
            version: revision.wrapping_mul(1_000_003)
                ^ ((cursor.block_index as u64) << 32)
                ^ ((self.zoom * 1000.0) as u64),
        }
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

    pub(crate) fn slash_view(&self) -> Option<renderer::SlashView> {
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
        Some(renderer::SlashView {
            query: state.query.clone(),
            rows,
            selected: state.selected.saturating_sub(state.start),
            version: state.version,
        })
    }
}

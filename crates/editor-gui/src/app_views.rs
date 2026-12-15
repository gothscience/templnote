//! View-model builders: translate app state into the plain-data
//! views the renderer draws each frame.
use super::*;

/// Row indices in `settings_rows()` when no wallpaper is active
/// (a "Clear wallpaper" row appears after Wallpaper while one
/// is, shifting everything below it by one — see
/// `App::blur_settings_row` / `activate_settings_row`).
pub(crate) const SETTINGS_WALLPAPER_ROW: usize = 9;
pub(crate) const SETTINGS_BLUR_ROW_BASE: usize = 10;

/// Kinds offered by the gutter menu's "Turn into" submenu, with
/// display labels. (Divider/Table/Math/Diagram/Footnote are
/// excluded: converting existing content into them is destructive
/// or meaningless from arbitrary text.)
pub(crate) const TURN_INTO_KINDS: &[(BlockKind, &str)] = &[
    (BlockKind::Paragraph, "Text"),
    (BlockKind::Heading1, "Heading 1"),
    (BlockKind::Heading2, "Heading 2"),
    (BlockKind::Heading3, "Heading 3"),
    (BlockKind::Heading4, "Heading 4"),
    (BlockKind::Heading5, "Heading 5"),
    (BlockKind::Heading6, "Heading 6"),
    (BlockKind::BulletList, "Bulleted list"),
    (BlockKind::NumberedList, "Numbered list"),
    (BlockKind::Todo, "To-do"),
    (BlockKind::Quote, "Quote"),
    (BlockKind::Callout, "Callout"),
    (BlockKind::Code, "Code"),
    (BlockKind::Toggle, "Toggle"),
    (BlockKind::Columns, "Columns"),
];

/// Applies two-way per-row hover springs (enter -> 1, leave -> 0,
/// velocity preserved) and stamps each row's hover progress.
fn apply_row_hover_springs(
    anims: &mut std::collections::HashMap<String, Spring>,
    rows: &mut [SidebarRowView],
) {
    for row in rows.iter_mut() {
        if anims.contains_key(&row.node_id) || row.hovered {
            let spring = anims
                .entry(row.node_id.clone())
                .or_insert_with(Spring::hover);
            spring.retarget(if row.hovered { 1.0 } else { 0.0 });
            row.hover_p = spring.value.clamp(0.0, 1.0);
        }
    }
}

/// Per-index mouse-hover springs for popup rows (the explorer
/// panels' two-way hover: 300/30 spring to 1 on hover, back to 0
/// on leave, velocity preserved). `keys` are the stable row keys
/// in display order; returns hover progress parallel to `keys`.
fn apply_index_hover_springs(
    anims: &mut HashMap<usize, Spring>,
    hovered: Option<usize>,
    keys: &[usize],
) -> Vec<f32> {
    // Retarget stale entries (keys scrolled out of the window or
    // no longer hovered) back to 0 so their springs can settle
    // and be dropped by step_hover_anims instead of retaining
    // target=1 forever.
    for (key, spring) in anims.iter_mut() {
        if Some(*key) != hovered {
            spring.retarget(0.0);
        }
    }
    keys.iter()
        .map(|&key| {
            if anims.contains_key(&key) || hovered == Some(key) {
                let spring = anims
                    .entry(key)
                    .or_insert_with(Spring::hover);
                spring.retarget(if hovered == Some(key) { 1.0 } else { 0.0 });
                spring.value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect()
}

/// Steps popup hover springs and drops settled, unhovered ones.
pub(crate) fn step_hover_anims(anims: &mut HashMap<usize, Spring>, dt: f32) {
    for spring in anims.values_mut() {
        spring.step(dt);
    }
    anims.retain(|_, spring| spring.target > 0.5 || !spring.settled(0.001));
}

/// Folds popup hover-spring progress into a scene version term so
/// the cached scene re-renders while hover washes fade.
fn hover_version(anims: &HashMap<usize, Spring>) -> u64 {
    anims.iter().fold(0u64, |acc, (&key, spring)| {
        acc.wrapping_mul(1_000_003)
            ^ ((spring.value.clamp(0.0, 1.0) * 2048.0).round() as u64)
            ^ ((key as u64).wrapping_mul(97) << 24)
    })
}

/// Folds accordion/hover animation progress into a version term so
/// the cached scene re-renders while rows animate (not frozen).
fn panel_anim_q(rows: &[SidebarRowView]) -> u64 {
    rows.iter().fold(0u64, |acc, row| {
        acc.wrapping_mul(1_000_003)
            ^ ((row.alpha.clamp(0.0, 1.0) * 2048.0).round() as u64)
            ^ (((row.y_offset * 16.0).round() as i64 as u64) << 16)
            ^ (((row.hover_p.clamp(0.0, 1.0) * 2048.0).round() as u64) << 24)
            ^ row.caret.as_ref().map_or(0u64, |c| {
                ((c.offset.0 * 32.0).round() as i64 as u64)
                    ^ (((c.offset.1 * 32.0).round() as i64 as u64) << 20)
            })
            ^ row
                .caret
                .as_ref()
                .and_then(|c| c.flash)
                .map_or(0u64, |(s, e, a)| {
                    ((s as u64) << 32)
                        ^ ((e as u64) << 48)
                        ^ (((a * 64.0).round() as i64 as u64) << 8)
                })
    })
}

/// Retargets a panel's selection-slide spring at the selected row
/// and returns (quantized version term, current spring value).
fn retarget_panel_sel_spring(
    slot: &mut Option<Spring>,
    rows: &[SidebarRowView],
) -> (u64, Option<f32>) {
    // Target is the row's *drawn* position including its accordion
    // y_offset, so the bar tracks the text during unfold/fold
    // animations instead of sitting at the base layout position.
    let target_y = rows
        .iter()
        .find(|row| row.selected)
        .map(|row| row.y + row.y_offset);
    if let Some(y) = target_y {
        match slot {
            Some(spring) => {
                // Full-travel glide (matches popup `retarget_sel`):
                // the highlight travels the whole distance to the
                // new row. Only large jumps (wrap-around, Home/End,
                // far clicks — more than 3 rows / 78px away) catch
                // up to within half a row with an approach velocity,
                // so long trees never sweep and rapid stepping
                // trails at most a few rows.
                let delta = y - spring.value;
                if delta.abs() > 78.0 {
                    let dir = delta.signum();
                    spring.value = y - dir * 13.0;
                    spring.velocity = dir * 100.0;
                }
                spring.retarget(y);
            }
            None => *slot = Some(Spring::sel(y)),
        }
    }
    let q = slot
        .as_ref()
        .map_or(0, |spring| (spring.value * 2.0).round() as i64 as u64);
    // Drawn position pinned exactly to the selected row,
    // mirroring the popup `clamped_sel_slide`: the spring may
    // trail during fast stepping, but the quad always sits
    // centered on the row's text in both directions (no
    // direction-dependent swing from a nonzero lag bound).
    let drawn_y = match (slot.as_ref(), target_y) {
        (Some(_), Some(y)) => Some(y),
        (Some(spring), None) => Some(spring.value),
        (None, _) => None,
    };
    (q, drawn_y)
}

/// First visible index that centers `selected` in a window of
/// `visible` rows (always-center auto-scroll for list popups).
pub(crate) fn center_window_start(selected: usize, len: usize, visible: usize) -> usize {
    if len == 0 || visible == 0 {
        return 0;
    }
    selected
        .saturating_sub(visible / 2)
        .min(len.saturating_sub(visible))
}

/// Builds the gutter context-menu items for the block at `idx`
/// (kind-specific rows appear/disappear; boundary moves disable).
pub(crate) fn build_block_menu_items(
    doc: &Document,
    path: &Cursor,
    source_blocks: &std::collections::HashSet<String>,
) -> Vec<BlockMenuItem> {
    let Some(block) = doc.block_at_cursor_path(path) else {
        return Vec::new();
    };
    let list_len = match path.column {
        None => doc.blocks().len(),
        Some((top, col)) => doc
            .blocks()
            .get(top)
            .and_then(|b| b.columns.as_ref())
            .and_then(|cols| cols.get(col))
            .map(|d| d.blocks().len())
            .unwrap_or(0),
    };
    let item = |label: &str,
                shortcut: Option<&'static str>,
                action: BlockMenuAction,
                danger: bool,
                disabled: bool,
                separator_before: bool| BlockMenuItem {
        label: label.to_string(),
        shortcut,
        action,
        danger,
        disabled,
        separator_before,
    };
    // Format submenus: alignment/font only where they render
    // meaningfully (not code/math/diagram/table/media); color +
    // highlight also apply to math/diagram/table spans. Code
    // blocks are excluded entirely (syntax highlighting owns
    // their colors, and they lay out monospaced left-aligned).
    let textual = !matches!(
        block.kind,
        BlockKind::Columns
            | BlockKind::Code
            | BlockKind::Math
            | BlockKind::Diagram
            | BlockKind::Table
            | BlockKind::Divider
            | BlockKind::Image
            | BlockKind::Audio
            | BlockKind::Video
            | BlockKind::File
    );
    let colorable = textual
        || matches!(
            block.kind,
            BlockKind::Math | BlockKind::Diagram | BlockKind::Table
        );
    let mut items = vec![
        item(
            "Turn into",
            None,
            BlockMenuAction::TurnIntoParent,
            false,
            false,
            false,
        ),
        item(
            "Duplicate",
            Some("Ctrl+Alt+D"),
            BlockMenuAction::Duplicate,
            false,
            false,
            true,
        ),
        item(
            "Move up",
            Some("Alt+Shift+Up"),
            BlockMenuAction::MoveUp,
            false,
            path.block_index == 0,
            false,
        ),
        item(
            "Move down",
            Some("Alt+Shift+Down"),
            BlockMenuAction::MoveDown,
            false,
            doc.block_subtree_end(path) >= list_len,
            false,
        ),
        item(
            "Copy as Markdown",
            None,
            BlockMenuAction::CopyMarkdown,
            false,
            false,
            false,
        ),
        item(
            "Select block",
            None,
            BlockMenuAction::SelectBlock,
            false,
            false,
            false,
        ),
    ];
    if textual {
        items.insert(
            1,
            item(
                "Alignment",
                None,
                BlockMenuAction::AlignParent,
                false,
                false,
                false,
            ),
        );
    }
    if colorable {
        let at = if textual { 2 } else { 1 };
        items.insert(
            at,
            item(
                "Text color",
                None,
                BlockMenuAction::TextColorParent,
                false,
                false,
                false,
            ),
        );
        items.insert(
            at + 1,
            item(
                "Highlight",
                None,
                BlockMenuAction::HighlightParent,
                false,
                false,
                false,
            ),
        );
    }
    if textual {
        let at = if colorable { 4 } else { 2 };
        items.insert(
            at,
            item(
                "Font",
                None,
                BlockMenuAction::FontParent,
                false,
                false,
                false,
            ),
        );
    }
    {
        let col_at = 1 + textual as usize + if colorable { 2 } else { 0 } + textual as usize;
        items.insert(
            col_at,
            item(
                "Column",
                None,
                BlockMenuAction::ColumnParent,
                false,
                false,
                false,
            ),
        );
    }
    if block.kind == BlockKind::Todo {
        items.push(item(
            if block.checked {
                "Mark incomplete"
            } else {
                "Mark complete"
            },
            None,
            BlockMenuAction::ToggleDone,
            false,
            false,
            false,
        ));
    }
    if block.kind == BlockKind::Toggle {
        items.push(item(
            if block.collapsed {
                "Expand"
            } else {
                "Collapse"
            },
            None,
            BlockMenuAction::ToggleCollapse,
            false,
            false,
            false,
        ));
    }
    if matches!(block.kind, BlockKind::Math | BlockKind::Diagram) {
        items.push(item(
            if source_blocks.contains(&block.id) {
                "Show rendered preview"
            } else {
                "Show source"
            },
            None,
            BlockMenuAction::ToggleSourcePreview,
            false,
            false,
            false,
        ));
    }
    items.push(item(
        "Delete",
        Some("Ctrl+Alt+Backspace"),
        BlockMenuAction::Delete,
        true,
        false,
        true,
    ));
    items
}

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
            Some(PanelItem::Properties) => self.properties_rows(self.sidebar_scroll),
            Some(PanelItem::Backlinks) => self.backlinks_rows(self.sidebar_scroll),
            None => self.assign_rows(PanelSide::Left),
        };
        let width = self.effective_panel_width(PanelSide::Left);
        let (mx, my) = self.logical_mouse_pos();
        mark_row_hover(&mut rows, mx, my, width);
        apply_row_hover_springs(&mut self.left_hover_anims, &mut rows);
        let hover_idx = rows
            .iter()
            .position(|row| row.hovered)
            .map(|i| i + 1)
            .unwrap_or(0);
        let (sel_q, selected_y) = retarget_panel_sel_spring(&mut self.left_sel_spring, &rows);
        let anim_q = panel_anim_q(&rows);
        SidebarView {
            open: true,
            width,
            focused: self.panel_focus == PanelFocus::Left,
            version: ((self.sidebar_version * 1024 + hover_idx as u64) ^ (sel_q << 48))
                ^ anim_q.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            selected_y,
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
            Some(PanelItem::Properties) => self.properties_rows(self.right_scroll),
            Some(PanelItem::Backlinks) => self.backlinks_rows(self.right_scroll),
            None => self.assign_rows(PanelSide::Right),
        };
        let width = self.effective_panel_width(PanelSide::Right);
        let (mx, my) = self.logical_mouse_pos();
        // Right panel occupies [logical_width - width, logical_width].
        let rel_x = mx - (self.logical_window_width() - width);
        mark_row_hover(&mut rows, rel_x, my, width);
        apply_row_hover_springs(&mut self.right_hover_anims, &mut rows);
        let hover_idx = rows
            .iter()
            .position(|row| row.hovered)
            .map(|i| i + 1)
            .unwrap_or(0);
        let (sel_q, selected_y) = retarget_panel_sel_spring(&mut self.right_sel_spring, &rows);
        let anim_q = panel_anim_q(&rows);
        RightPanelView {
            open: true,
            width,
            focused: self.panel_focus == PanelFocus::Right,
            version: ((self.right_version * 1024 + hover_idx as u64) ^ (sel_q << 48))
                ^ anim_q.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            selected_y,
            rows,
        }
    }

    pub(crate) fn switcher_view(&mut self) -> Option<SwitcherView> {
        let sw = self.switcher.as_ref()?;
        let empty_query = sw.query.trim().is_empty() && sw.filter.is_none();
        fn group_key(hit: &GlobalHit, empty_query: bool) -> &'static str {
            if empty_query && hit.kind == GlobalHitKind::Page {
                if hit.favorite { "Favorites" } else { "Recent" }
            } else {
                match hit.kind {
                    GlobalHitKind::Page => "Pages",
                    GlobalHitKind::DatabaseItem => "Database items",
                    GlobalHitKind::Block => "Occurrences",
                    GlobalHitKind::File => "Files",
                    GlobalHitKind::Folder => "Folders",
                }
            }
        }
        fn clean_snippet(snippet: &str) -> String {
            // Prefer the line containing the bracketed match.
            let line = snippet
                .lines()
                .find(|l| l.contains('['))
                .unwrap_or_else(|| snippet.lines().next().unwrap_or_default());
            line.replace(['[', ']'], "")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        }
        fn wrap_matches(text: &str, terms: &[String]) -> String {
            if terms.is_empty() || text.is_empty() {
                return text.to_owned();
            }
            let lower = text.to_lowercase();
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            for term in terms {
                if term.is_empty() {
                    continue;
                }
                let mut from = 0;
                while from < lower.len() {
                    match lower[from..].find(term.as_str()) {
                        Some(pos) => {
                            ranges.push((from + pos, from + pos + term.len()));
                            from += pos + term.len().max(1);
                        }
                        None => break,
                    }
                }
            }
            if ranges.is_empty() {
                return text.to_owned();
            }
            ranges.sort_unstable();
            let mut out = String::with_capacity(text.len() + 4);
            let mut cur = 0usize;
            for (start, end) in ranges {
                let (start, end) = (start.min(text.len()), end.min(text.len()));
                if start < cur || end <= start {
                    continue;
                }
                if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
                    continue;
                }
                out.push_str(&text[cur..start]);
                out.push('[');
                out.push_str(&text[start..end]);
                out.push(']');
                cur = end;
            }
            out.push_str(&text[cur..]);
            out
        }
        let terms: Vec<String> = sw
            .query
            .to_lowercase()
            .split_whitespace()
            .map(|t| t.to_owned())
            .collect();
        // Paths are always shown relative to the Templnote working
        // directory, never absolute. The library root itself renders
        // as an empty string (a row then shows just its name).
        let rel_display = |path: &str| -> String {
            let p = std::path::Path::new(path);
            if let Some(lib) = &self.library_dir
                && let Ok(rest) = p.strip_prefix(lib)
            {
                return rest.to_string_lossy().into_owned();
            }
            // Outside the library: fall back to the final component
            // rather than ever displaying an absolute path.
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let start = sw.start.min(sw.results.len());
        let end = (start + 8).min(sw.results.len());
        let mut rows: Vec<SwitcherRowView> = Vec::new();
        let mut prev_key: Option<&'static str> = None;
        for (idx, hit) in sw.results.iter().enumerate().skip(start).take(end - start) {
            let key = group_key(hit, empty_query);
            if prev_key != Some(key) {
                rows.push(SwitcherRowView {
                    header: Some(key.to_owned()),
                    title_hi: String::new(),
                    sub_hi: String::new(),
                    icon: None,
                    hit_index: None,
                });
                prev_key = Some(key);
            }
            let snippet = clean_snippet(&hit.snippet);
            let (sub, icon): (String, Option<&'static str>) = match hit.kind {
                GlobalHitKind::Page => (
                    if snippet.is_empty()
                        || !terms.iter().any(|t| snippet.to_lowercase().contains(t))
                    {
                        hit.context.clone()
                    } else {
                        snippet
                    },
                    Some("file-text"),
                ),
                GlobalHitKind::DatabaseItem => (
                    if snippet.is_empty()
                        || !terms.iter().any(|t| snippet.to_lowercase().contains(t))
                    {
                        hit.context.clone()
                    } else {
                        format!("{} · {}", hit.context, snippet)
                    },
                    Some("table"),
                ),
                GlobalHitKind::Block => (hit.context.clone(), Some("file-text")),
                GlobalHitKind::File => (rel_display(&hit.context), Some("file")),
                GlobalHitKind::Folder => (rel_display(&hit.context), Some("folder")),
            };
            let title = if hit.title.trim().is_empty() {
                "Untitled".to_owned()
            } else {
                hit.title.clone()
            };
            let title_hi = wrap_matches(&title, &terms);
            let sub_hi = wrap_matches(&sub, &terms);
            rows.push(SwitcherRowView {
                header: None,
                title_hi,
                sub_hi,
                icon,
                hit_index: Some(idx),
            });
        }
        if rows.is_empty() {
            rows.push(SwitcherRowView {
                header: None,
                title_hi: "No results".to_owned(),
                sub_hi: String::new(),
                icon: None,
                hit_index: None,
            });
        }
        let (alpha, y_offset, grow) = (
            sw.alpha_spring.value.clamp(0.0, 1.0),
            sw.y_spring.value,
            sw.alpha_spring.value,
        );
        let query = sw.query.clone();
        let selected = sw.selected;
        let filter_label = match sw.filter {
            None => "All scopes · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned(),
            Some(GlobalHitKind::Page) => {
                "Pages · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned()
            }
            Some(GlobalHitKind::Block) => {
                "Blocks · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned()
            }
            Some(GlobalHitKind::DatabaseItem) => {
                "Database items · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned()
            }
            Some(GlobalHitKind::File) => {
                "Files · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned()
            }
            Some(GlobalHitKind::Folder) => {
                "Folders · Tab cycles · Alt+1–6 scopes · Ctrl+Enter reveals".to_owned()
            }
        };
        let base_version = sw.version;
        let (sel_y, version, hover_p) = {
            let (lx, ly) = self.logical_mouse_pos();
            let hovered = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.switcher_at_point(lx, ly));
            let sw = self.switcher.as_mut()?;
            sw.sel_spring.retarget_sel(sw.selected as f32);
            let keys: Vec<usize> = rows
                .iter()
                .enumerate()
                .map(|(i, row)| row.hit_index.unwrap_or(usize::MAX - i))
                .collect();
            let hover_p = apply_index_hover_springs(&mut sw.hover_anims, hovered, &keys);
            // Map the fractional result index onto display rows
            // (headers inserted at group boundaries within the window).
            let frac = sw
                .sel_spring
                .value
                .clamp(start as f32, end.saturating_sub(1) as f32);
            let disp_of = |result_idx: usize, results: &[GlobalHit], start: usize| -> f32 {
                let mut headers = 0usize;
                let mut prev: Option<&'static str> = None;
                for hit in &results[start..=result_idx] {
                    let key = group_key(hit, empty_query);
                    if prev != Some(key) {
                        headers += 1;
                        prev = Some(key);
                    }
                }
                (result_idx - start + headers) as f32
            };
            let i0 = frac.floor() as usize;
            let i1 = (i0 + 1).min(end.saturating_sub(1));
            let t = frac - i0 as f32;
            let (d0, d1) = if end > start {
                (
                    disp_of(i0, &sw.results, start),
                    disp_of(i1, &sw.results, start),
                )
            } else {
                (0.0, 0.0)
            };
            let sel_y = d0 + (d1 - d0) * t;
            let version = base_version
                ^ (((sw.sel_spring.value * 100.0).round() as i64 as u64) << 32)
                ^ (((sw.alpha_spring.value * 1000.0).round() as i64 as u64) << 48)
                ^ hover_version(&sw.hover_anims);
            (sel_y, version, hover_p)
        };
        Some(SwitcherView {
            alpha,
            y_offset,
            grow,
            filter_label,
            query,
            caret_offset: self.switcher_glide.offset,
            sel: self.switcher.as_ref().and_then(|sw| sw.sel),
            flash: self.field_flash(FieldKind::Switcher),
            rows,
            selected,
            sel_y,
            version,
            hover_p,
        })
    }

    pub(crate) fn database_view(&mut self) -> Option<DatabaseView> {
        let db = self.database.as_ref()?;
        let columns = db.schema.iter().map(|p| p.name.clone()).collect();
        let rows = db.view_rows.clone();
        let selected = db.selected;
        let editing = db.editing.clone();
        let edit_sel = db.edit_sel;
        let scroll_x = db.scroll_x;
        let scroll_y = db.scroll_y;
        let (editor_alpha, new_row, version) = {
            let db = self.database.as_mut()?;
            db.sel_col_spring.retarget_sel(db.selected.1 as f32);
            db.sel_row_spring.retarget_sel(db.selected.0 as f32);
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
                ^ (((db.sel_row_spring.value * 100.0).round() as i64 as u64) << 32)
                ^ (((db.sel_col_spring.value * 100.0).round() as i64 as u64) << 48);
            (editor_alpha, new_row, version)
        };
        let version = version
            ^ ((self.db_glide.offset.0 * 32.0).round() as i64 as u64)
            ^ (((self.db_glide.offset.1 * 32.0).round() as i64 as u64) << 20)
            ^ self.field_flash(FieldKind::Db).map_or(0u64, |(s, e, a)| {
                ((s as u64) << 32)
                    ^ ((e as u64) << 48)
                    ^ (((a * 64.0).round() as i64 as u64) << 8)
            });
        Some(DatabaseView {
            columns,
            rows,
            selected,
            editing,
            scroll_x,
            scroll_y,
            version,
            editor_alpha,
            new_row,
            caret_offset: self.db_glide.offset,
            sel: edit_sel,
            flash: self.field_flash(FieldKind::Db),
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
        let block = self.doc.block_at_cursor_path(&cursor);
        let kind_label = if block.is_some_and(|b| b.kind == BlockKind::Code) {
            let block = block.unwrap();
            match &block.language {
                Some(lang) => format!("Code · {lang}"),
                None => "Code".to_string(),
            }
        } else {
            block.map(|b| b.kind.display_name().to_string()).unwrap_or_default()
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
        let wallpaper_value =
            if let Some(path) = self.background.strip_prefix("wallpaper:") {
                let raw_name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Custom".to_string());
                if raw_name.chars().count() > 26 {
                    let skip = raw_name.chars().count() - 25;
                    format!(
                        "\u{2026}{}",
                        raw_name.chars().skip(skip).collect::<String>()
                    )
                } else {
                    raw_name
                }
            } else {
                "None".to_string()
            };
        let theme_value = renderer::themes::find_preset(&self.theme_preset).name.clone();
        let mut rows = vec![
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
            (
                "Editor size".to_string(),
                format!("{} pt", self.editor_font_size.round() as i32),
            ),
            ("Window size".to_string(), "Reset to default".to_string()),
            (
                "Snow theme (3D)".to_string(),
                if self.snow_theme {
                    "On".to_string()
                } else {
                    "Off".to_string()
                },
            ),
            ("Wallpaper".to_string(), wallpaper_value),
            (
                "Blur".to_string(),
                format!("{}%", (self.backdrop_blur * 100.0).round() as i32),
            ),
            (
                "Debug block borders".to_string(),
                if self.debug_borders {
                    "On".to_string()
                } else {
                    "Off".to_string()
                },
            ),
            ("Theme".to_string(), theme_value),
        ];
        // While a wallpaper is active, a dedicated Clear row
        // appears right below Wallpaper (shifting Blur/Debug/
        // Theme down by one — indices handled in
        // `activate_settings_row` / `blur_settings_row`).
        if self.background.starts_with("wallpaper:") {
            rows.insert(
                SETTINGS_WALLPAPER_ROW + 1,
                (
                    "Clear wallpaper".to_string(),
                    "Restore preset".to_string(),
                ),
            );
        }
        rows
    }

    pub(crate) fn settings_wallpaper_active(&self) -> bool {
        self.background.starts_with("wallpaper:")
    }

    /// Row index of the Blur slider, accounting for the
    /// conditional Clear-wallpaper row above it.
    pub(crate) fn blur_settings_row(&self) -> usize {
        SETTINGS_BLUR_ROW_BASE + usize::from(self.settings_wallpaper_active())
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
        version ^= (self.debug_borders as u64) << 37;
        version ^= (renderer::themes::preset_index(&self.theme_preset) as u64) << 38;
        version ^= self.background_version.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        version ^= ((self.backdrop_blur * 100.0).round() as u64) << 24;
        version ^=
            ((self.editor_font_size * 100.0).round() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let (mlx, mly) = self.logical_mouse_pos();
        let dd_hover_win = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.font_dropdown_at_point(mlx, mly));
        let settings_hovered = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.settings_at_point(mlx, mly));
        let dropdown = match &mut self.font_dropdown {
            Some(dd) => {
                dd.sel_spring.retarget_sel(dd.selected as f32);
                version ^= (dd.selected as u64) << 48
                    ^ ((dd.scroll as u64) << 52)
                    ^ ((dd.options.len() as u64) << 20)
                    ^ (dd.category as u64) << 58;
                let start = dd.scroll.min(dd.options.len());
                let end = (start + 8).min(dd.options.len());
                version ^= ((dd.sel_spring.value * 100.0).round() as i64 as u64) << 16;
                let hovered = dd_hover_win.map(|window_idx| start + window_idx);
                let keys: Vec<usize> = (start..end).collect();
                let hover_p = apply_index_hover_springs(&mut dd.hover_anims, hovered, &keys);
                version ^= hover_version(&dd.hover_anims);
                Some(FontDropdownView {
                    row_index: match dd.category {
                        FontCategory::Editor => 3,
                        FontCategory::Ui => 4,
                        FontCategory::Code => 5,
                        FontCategory::EditorSize => 6,
                    },
                    options: dd.options[start..end].to_vec(),
                    selected_in_window: dd.selected.saturating_sub(start),
                    sel_y: dd.sel_spring.value - start as f32,
                    alpha: dd.alpha_spring.value.clamp(0.0, 1.0),
                    grow: dd.alpha_spring.value,
                    hover_p,
                })
            }
            None => None,
        };
        match &mut self.settings_sel_spring {
            Some(spring) => spring.retarget_sel(selected as f32),
            None => {
                self.settings_sel_spring =
                    Some(Spring::sel(selected as f32));
            }
        }
        let sel_y = self.settings_sel_spring.as_ref().map_or(0.0, |s| s.value);
        version ^= ((sel_y * 100.0).round() as i64 as u64) << 8;
        let row_keys: Vec<usize> = (0..rows.len()).collect();
        let hover_p =
            apply_index_hover_springs(&mut self.settings_hover_anims, settings_hovered, &row_keys);
        version ^= hover_version(&self.settings_hover_anims);
        let (alpha, y_offset) = (
            self.settings_alpha_spring
                .as_ref()
                .map_or(1.0, |s| s.value.clamp(0.0, 1.0)),
            self.settings_y_spring.as_ref().map_or(0.0, |s| s.value),
        );
        let blur = Some((self.blur_settings_row(), self.backdrop_blur));
        // Keep the selected settings row centered when the page is
        // too short to show every row.
        let visible_rows =
            (((self.logical_window_height() - renderer::TOOLBAR_H - renderer::STATUS_H - 96.0)
                .max(34.0))
                / 34.0) as usize;
        let first_row = center_window_start(selected, rows.len(), visible_rows);
        Some(SettingsView {
            rows,
            selected,
            first_row,
            sel_y,
            version,
            dropdown,
            blur,
            alpha,
            y_offset,
            hover_p,
        })
    }

    /// Builds the emoji picker view (visible window of results).
    pub(crate) fn emoji_view(&mut self) -> Option<EmojiView> {
        let picker = self.emoji_picker.as_ref()?;
        let start = (picker.scroll_row * EMOJI_COLS).min(picker.results.len());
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
        let n_cells = cells.len();
        let (sel_frac, version, hover_p) = {
            let (lx, ly) = self.logical_mouse_pos();
            let hovered = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.emoji_at_point(lx, ly))
                .map(|window_idx| start + window_idx);
            let picker = self.emoji_picker.as_mut()?;
            picker.sel_spring.retarget_sel(picker.selected as f32);
            let sel_frac = picker.sel_spring.value - start as f32;
            let keys: Vec<usize> = (start..start + n_cells).collect();
            let hover_p = apply_index_hover_springs(&mut picker.hover_anims, hovered, &keys);
            let version = base_version
                ^ (((picker.sel_spring.value * 100.0).round() as i64 as u64) << 32)
                ^ hover_version(&picker.hover_anims);
            (sel_frac, version, hover_p)
        };
        Some(EmojiView {
            alpha,
            y_offset,
            query,
            caret_offset: self.emoji_glide.offset,
            sel: self.emoji_picker.as_ref().and_then(|p| p.sel),
            flash: self.field_flash(FieldKind::Emoji),
            sel_frac,
            cells,
            version,
            hover_p,
        })
    }

    /// Saves the current page's caret + scroll for later restoration.
    pub(crate) fn toolbar_view(&self) -> ToolbarView {
        ToolbarView {
            left_open: self.left_panel.open,
            right_open: self.right_panel.open,
            can_back: !self.history_back.is_empty(),
            can_forward: !self.history_forward.is_empty(),
            search_open: self.switcher.is_some(),
            version: self.toolbar_version,
        }
    }

    /// Block gutter context menu popup (slash-pattern springs).
    pub(crate) fn block_menu_view(&mut self) -> Option<BlockMenuView> {
        let menu = self.block_menu.as_ref()?;
        let (anchor_x, anchor_y) = self
            .renderer
            .as_ref()
            .and_then(|r| r.gutter_rect_for(&renderer::path_from_cursor(&menu.block_path)))
            .map(|(x, y, w, _h)| (x + w + 6.0, y))
            .unwrap_or((0.0, 0.0));
        let (sel_y, sub_sel_y, hover_p, sub_hover_p) = {
            let (lx, ly) = self.logical_mouse_pos();
            let hit = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.block_menu_at_point(lx, ly));
            let (hovered, sub_hovered) = match hit {
                Some(BlockMenuHit::Main(i)) => (Some(i), None),
                Some(BlockMenuHit::Sub(i)) => (None, Some(i)),
                _ => (None, None),
            };
            let menu = self.block_menu.as_mut()?;
            menu.sel_spring.retarget_sel(menu.selected as f32);
            menu.sub_sel_spring.retarget_sel(menu.sub_selected as f32);
            let main_keys: Vec<usize> = (0..menu.items.len()).collect();
            let hover_p = apply_index_hover_springs(&mut menu.hover_anims, hovered, &main_keys);
            let sub_keys: Vec<usize> = (0..menu.sub_items.len()).collect();
            let sub_hover_p =
                apply_index_hover_springs(&mut menu.sub_hover_anims, sub_hovered, &sub_keys);
            (
                menu.sel_spring.value,
                menu.sub_sel_spring.value,
                hover_p,
                sub_hover_p,
            )
        };
        let menu = self.block_menu.as_ref()?;
        let items = menu
            .items
            .iter()
            .map(|item| BlockMenuRowView {
                label: item.label.clone(),
                shortcut: item.shortcut.map(str::to_string),
                danger: item.danger,
                disabled: item.disabled,
                has_submenu: matches!(
                    item.action,
                    BlockMenuAction::TurnIntoParent
                        | BlockMenuAction::AlignParent
                        | BlockMenuAction::TextColorParent
                        | BlockMenuAction::HighlightParent
                        | BlockMenuAction::FontParent
                        | BlockMenuAction::ColumnParent
                ),
                separator_before: item.separator_before,
            })
            .collect::<Vec<_>>();
        let submenu = if menu.sub_open || menu.sub_alpha_spring.value > 0.01 {
            let avail_h =
                (self.logical_window_height() - renderer::TOOLBAR_H - renderer::STATUS_H - 16.0)
                    .max(28.0);
            let visible = (((avail_h - 12.0) / 28.0) as usize)
                .max(1)
                .min(menu.sub_items.len());
            let start = center_window_start(menu.sub_selected, menu.sub_items.len(), visible);
            Some(BlockSubmenuView {
                start,
                visible,
                items: menu
                    .sub_items
                    .iter()
                    .map(|item| BlockSubmenuRowView {
                        label: item.label.clone(),
                        checked: item.checked,
                    })
                    .collect(),
                selected: menu.sub_selected,
                sel_y: sub_sel_y,
                alpha: menu.sub_alpha_spring.value.clamp(0.0, 1.0),
                hover_p: sub_hover_p,
            })
        } else {
            None
        };
        let version = ({
            let p = renderer::path_from_cursor(&menu.block_path);
            ((p.top as u64) << 40)
                ^ ((p.column.map_or(0xFFFF, |c| c as u64)) << 32)
                ^ ((p.index as u64) << 24)
        })
            ^ ((menu.selected as u64) << 32)
            ^ ((menu.sub_open as u64) << 31)
            ^ ((menu.sub_selected as u64) << 24)
            ^ (((menu.alpha_spring.value.clamp(0.0, 1.0) * 2048.0).round() as u64) << 8)
            ^ ((menu.y_spring.value * 32.0).round() as u64)
            ^ (((sel_y * 100.0).round() as u64) << 48)
            ^ (((sub_sel_y * 100.0).round() as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
            ^ (((menu.sub_alpha_spring.value.clamp(0.0, 1.0) * 2048.0).round() as u64) << 16)
            ^ hover_version(&menu.hover_anims)
            ^ hover_version(&menu.sub_hover_anims)
            ^ (menu.items.len() as u64);
        Some(BlockMenuView {
            anchor_x,
            anchor_y,
            items,
            selected: menu.selected,
            sel_y,
            alpha: menu.alpha_spring.value.clamp(0.0, 1.0),
            y_offset: menu.y_spring.value,
            submenu,
            version,
            hover_p,
        })
    }

    /// Page header view (cover + centered title + tags row) for
    /// the renderer; hidden while a database/settings page is up.
    pub(crate) fn header_view(&self) -> Option<renderer::HeaderView> {
        if self.database.is_some() || self.settings_open {
            return None;
        }
        let (lx, ly) = self.logical_mouse_pos();
        let (hover_cover, hover_title) = self.renderer.as_ref().map_or((false, false), |r| {
            (r.point_in_cover_band(lx, ly), r.point_in_title_zone(lx, ly))
        });
        Some(renderer::HeaderView {
            title: self.page_title.clone(),
            title_edit: self
                .title_edit
                .as_ref()
                .map(|e| (e.buffer.clone(), e.caret)),
            sel: self
                .title_edit
                .as_ref()
                .and_then(|e| sel_range(e.caret, e.anchor)),
            flash: self.field_flash(FieldKind::Title),
            tags: self.page_tags.clone(),
            cover_id: self.cover_id.clone(),
            cover_trim: self.cover_trim,
            focal_x: self.cover_focal_x,
            focal_y: self.cover_focal_y,
            zoom: self.cover_zoom,
            cover_anim: self.cover_anim.value,
            hover_alpha: self.cover_hover_alpha.value,
            caret_offset: self.title_glide.offset,
            hover_cover,
            hover_title,
            dragging_cover: self.cover_drag.is_some(),
        })
    }

    /// Properties panel rows: favorite/archived toggles, tags,
    /// free-form page properties, and an "add" row. Editing shows
    /// the live buffer with a caret block; fading-out edits fade
    /// their label with the edit spring's alpha.
    pub(crate) fn properties_rows(&self, scroll: f32) -> Vec<SidebarRowView> {
        let row_h = SIDEBAR_ROW_H;
        let mut all: Vec<(String, String, Option<&'static str>, usize)> = Vec::new();
        let fav = if self.page_flags.0 { "★ on" } else { "○ off" };
        all.push((
            "meta:favorite".to_owned(),
            format!("Favorite · {fav}"),
            Some("flag"),
            0,
        ));
        let arc = if self.page_flags.1 { "on" } else { "off" };
        all.push((
            "meta:archived".to_owned(),
            format!("Archived · {arc}"),
            None,
            0,
        ));
        let tags_label = if self.page_tags.is_empty() {
            "Tags · (none)".to_owned()
        } else {
            format!("Tags · {}", self.page_tags.join(", "))
        };
        all.push(("meta:tags".to_owned(), tags_label, None, 0));
        let cover_label = if self.cover_id.is_some() {
            "Cover · Change image".to_owned()
        } else {
            "Cover · Add image".to_owned()
        };
        all.push(("meta:cover".to_owned(), cover_label, Some("image-plus"), 0));
        for (key, value) in &self.page_meta {
            // Cover state and hidden keys are not free-form properties.
            if key.starts_with('_')
                || matches!(
                    key.as_str(),
                    "cover" | "cover_x" | "cover_y" | "cover_zoom" | "cover_trim_v2"
                )
            {
                continue;
            }
            let shown = match value {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            all.push((
                format!("meta:prop:{key}"),
                format!("{key}: {shown}"),
                None,
                0,
            ));
        }
        all.push((
            "meta:add".to_owned(),
            "+ Add property…".to_owned(),
            None,
            0,
        ));
        // Live edit buffer replaces its row's label; only that
        // row fades with the edit spring (in on open, out on
        // commit/cancel).
        let mut edit_id: Option<String> = None;
        let mut edit_alpha = 1.0f32;
        if let Some(edit) = &self.meta_edit {
            edit_alpha = edit.alpha_spring.value.clamp(0.0, 1.0);
            edit_id = Some(if edit.key.is_empty() {
                "meta:add".to_owned()
            } else if edit.key == "tags" {
                "meta:tags".to_owned()
            } else {
                format!("meta:prop:{}", edit.key)
            });
            if let Some(id) = &edit_id {
                for row in all.iter_mut() {
                    if &row.0 == id {
                        row.1 = edit.buffer.clone();
                    }
                }
            }
        }
        let edit_caret = self.meta_edit.as_ref().map(|edit| RowCaret {
            byte: edit.buffer.len(),
            offset: self.meta_glide.offset,
            kind: RowCaretKind::Meta,
            sel: edit.sel,
            flash: self.field_flash(FieldKind::Meta),
        });
        let start = (scroll / row_h).floor().max(0.0) as usize;
        all.into_iter()
            .enumerate()
            .skip(start)
            .take(80)
            .map(|(i, (node_id, label, icon, depth))| {
                let alpha = if edit_id.as_ref() == Some(&node_id) {
                    edit_alpha
                } else {
                    1.0
                };
                let caret = if edit_id.as_ref() == Some(&node_id) {
                    edit_caret
                } else {
                    None
                };
                SidebarRowView {
                    selected: self.selected_node.as_ref() == Some(&node_id),
                    node_id,
                    label,
                    depth,
                    y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + 8.0,
                    icon,
                    chevron_down: None,
                    chevron_p: 0.0,
                    hovered: false,
                    hover_p: 0.0,
                    alpha,
                    y_offset: 0.0,
                    deletable: false,
                    caret,
                }
            })
            .collect()
    }

    /// Backlinks panel rows: pages linking here, then broken
    /// links library-wide (click either to jump to its source).
    pub(crate) fn backlinks_rows(&self, scroll: f32) -> Vec<SidebarRowView> {
        let row_h = SIDEBAR_ROW_H;
        let mut all: Vec<(String, String, Option<&'static str>)> = Vec::new();
        all.push((
            "meta:section:backlinks".to_owned(),
            format!("Linked from ({})", self.page_backlinks.len()),
            None,
        ));
        if self.page_backlinks.is_empty() {
            all.push((
                "meta:none".to_owned(),
                "(No backlinks yet)".to_owned(),
                None,
            ));
        }
        for (i, link) in self.page_backlinks.iter().enumerate() {
            let title = if link.source_page_title.trim().is_empty() {
                "Untitled"
            } else {
                link.source_page_title.as_str()
            };
            all.push((
                format!("backlink:{i}"),
                format!("{title} · {}", link.link_text),
                Some("file-text"),
            ));
        }
        all.push((
            "meta:section:broken".to_owned(),
            format!("Broken links ({})", self.broken_links_all.len()),
            None,
        ));
        for (i, link) in self.broken_links_all.iter().enumerate() {
            let title = if link.source_page_title.trim().is_empty() {
                "Untitled"
            } else {
                link.source_page_title.as_str()
            };
            all.push((
                format!("brokenlink:{i}"),
                format!("⚠ {} → {} ({})", link.link_text, link.target_ref, title),
                Some("triangle-alert"),
            ));
        }
        let start = (scroll / row_h).floor().max(0.0) as usize;
        all.into_iter()
            .enumerate()
            .skip(start)
            .take(80)
            .map(|(i, (node_id, label, icon))| SidebarRowView {
                selected: self.selected_node.as_ref() == Some(&node_id),
                node_id,
                label,
                depth: 0,
                y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + 8.0,
                icon,
                chevron_down: None,
                chevron_p: 0.0,
                hovered: false,
                hover_p: 0.0,
                alpha: 1.0,
                y_offset: 0.0,
                deletable: false,
                caret: None,
            })
            .collect()
    }

    /// `[[` completion popup view (slash-pattern springs).
    pub(crate) fn link_popup_view(&mut self) -> Option<renderer::LinkPopupView> {
        let state = self.link_popup.as_ref()?;
        let start = state.start.min(state.results.len());
        let end = (start + 8).min(state.results.len());
        let rows: Vec<String> = if state.results.is_empty() {
            vec!["No matching pages".to_owned()]
        } else {
            state.results[start..end]
                .iter()
                .map(|c| {
                    if c.title.trim().is_empty() {
                        "Untitled".to_owned()
                    } else {
                        c.title.clone()
                    }
                })
                .collect()
        };
        let (alpha, y_offset) = (
            state.alpha_spring.value.clamp(0.0, 1.0),
            state.y_spring.value,
        );
        let query_start = state.query_start + 2;
        let cursor = self.doc.cursor();
        let query = if cursor.block_index == state.block_path.block_index
            && cursor.column == state.block_path.column
        {
            let text = self
                .doc
                .block_at_cursor_path(&state.block_path)
                .map(|b| b.plain_text())
                .unwrap_or_default();
            text.get(query_start..cursor.byte_offset.min(text.len()))
                .unwrap_or("")
                .trim_end_matches(']')
                .to_owned()
        } else {
            String::new()
        };
        let selected = state.selected.saturating_sub(state.start);
        let base_version = state.version;
        let start0 = state.start;
        let (sel_y, version, hover_p) = {
            let (lx, ly) = self.logical_mouse_pos();
            let hovered = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.link_popup_at_point(lx, ly))
                .map(|relative| start0 + relative);
            let state = self.link_popup.as_mut()?;
            state.sel_spring.retarget_sel(state.selected as f32);
            let sel_y = state.sel_spring.value - state.start as f32;
            let keys: Vec<usize> = (state.start..state.start + rows.len()).collect();
            let hover_p = apply_index_hover_springs(&mut state.hover_anims, hovered, &keys);
            let version = base_version
                ^ (((state.sel_spring.value * 100.0).round() as i64 as u64) << 32)
                ^ hover_version(&state.hover_anims)
                ^ (((state.alpha_spring.value.clamp(0.0, 1.0) * 2048.0).round() as u64) << 8);
            (sel_y, version, hover_p)
        };
        Some(renderer::LinkPopupView {
            alpha,
            y_offset,
            query,
            rows,
            selected,
            sel_y,
            version,
            hover_p,
        })
    }

    /// Link hover preview card view.
    pub(crate) fn link_preview_view(&mut self) -> Option<renderer::LinkPreviewView> {
        let state = self.link_preview.as_ref()?;
        Some(renderer::LinkPreviewView {
            x: state.x,
            y: state.y,
            lines: state.lines.clone(),
            broken: state.broken,
            alpha: state.alpha_spring.value.clamp(0.0, 1.0),
            y_offset: state.y_spring.value,
            version: state.version
                ^ (((state.alpha_spring.value.clamp(0.0, 1.0) * 2048.0).round() as u64) << 8)
                ^ ((state.y_spring.value * 32.0).round() as i64 as u64),
        })
    }

    pub(crate) fn slash_view(&mut self) -> Option<renderer::SlashView> {
        if let Some(state) = &mut self.slash_menu {
            refresh_slash_filter(state, self.doc.cursor().column.is_some());
        }
        let state = self.slash_menu.as_ref()?;
        let filtered = &state.filtered;
        let start = state.start.min(filtered.len());
        let end = (start + 8).min(filtered.len());
        let rows: Vec<String> = if filtered.is_empty() {
            vec!["No matching commands".to_owned()]
        } else {
            filtered[start..end]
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
        let start0 = state.start;
        let (sel_y, version, hover_p) = {
            let (lx, ly) = self.logical_mouse_pos();
            let hovered = self
                .renderer
                .as_ref()
                .and_then(|renderer| renderer.slash_at_point(lx, ly))
                .map(|relative| start0 + relative);
            let state = self.slash_menu.as_mut()?;
            state.sel_spring.retarget_sel(state.selected as f32);
            let sel_y = state.sel_spring.value - state.start as f32;
            let keys: Vec<usize> = (state.start..state.start + rows.len()).collect();
            let hover_p = apply_index_hover_springs(&mut state.hover_anims, hovered, &keys);
            let version = base_version
                ^ (((state.sel_spring.value * 100.0).round() as i64 as u64) << 32)
                ^ hover_version(&state.hover_anims);
            (sel_y, version, hover_p)
        };
        Some(renderer::SlashView {
            alpha,
            y_offset,
            query,
            rows,
            selected,
            sel_y,
            version,
            hover_p,
        })
    }
}

/// Marks the row under the mouse (panel-relative x) as hovered.
fn mark_row_hover(rows: &mut [SidebarRowView], mx: f32, my: f32, panel_w: f32) {
    for row in rows.iter_mut() {
        // Hover follows the drawn position (including accordion
        // y_offset), matching hit rects and glyph placement.
        let drawn_y = row.y + row.y_offset;
        row.hovered =
            mx >= 0.0 && mx < panel_w && my >= drawn_y && my < drawn_y + SIDEBAR_ROW_H;
        if row.hovered {
            break;
        }
    }
}

#[cfg(test)]
mod block_menu_tests {
    use editor_core::{Block, BlockKind, Document};

    use super::build_block_menu_items;

    fn test_doc() -> Document {
        let mut toggle = Block::new(BlockKind::Toggle, "parent");
        toggle.collapsed = true;
        let mut child = Block::new(BlockKind::Paragraph, "child");
        child.level = 1;
        Document::from_blocks(vec![
            Block::new(BlockKind::Paragraph, "first"),
            Block::new(BlockKind::Todo, "task"),
            toggle,
            child,
            Block::new(BlockKind::Paragraph, "last"),
        ])
    }

    #[test]
    fn menu_items_kind_specific_rows() {
        let doc = test_doc();
        let para = build_block_menu_items(&doc, &editor_core::Cursor::new(0, 0), &std::collections::HashSet::new());
        assert!(para.iter().all(|i| i.label != "Mark complete"));
        assert!(para.iter().all(|i| i.label != "Collapse"));

        let todo = build_block_menu_items(&doc, &editor_core::Cursor::new(1, 0), &std::collections::HashSet::new());
        assert!(todo.iter().any(|i| i.label == "Mark complete"));

        let toggle = build_block_menu_items(&doc, &editor_core::Cursor::new(2, 0), &std::collections::HashSet::new());
        assert!(toggle.iter().any(|i| i.label == "Expand"));
    }

    #[test]
    fn menu_items_boundary_disables_and_danger_delete() {
        let doc = test_doc();
        let first = build_block_menu_items(&doc, &editor_core::Cursor::new(0, 0), &std::collections::HashSet::new());
        let up = first.iter().find(|i| i.label == "Move up").unwrap();
        assert!(up.disabled);
        let down = first.iter().find(|i| i.label == "Move down").unwrap();
        assert!(!down.disabled);

        let last = build_block_menu_items(&doc, &editor_core::Cursor::new(4, 0), &std::collections::HashSet::new());
        let down = last.iter().find(|i| i.label == "Move down").unwrap();
        assert!(down.disabled);

        // Toggle at 2 has subtree ending at 4 (child at 3): still
        // movable down (past "last"), so not disabled.
        let toggle = build_block_menu_items(&doc, &editor_core::Cursor::new(2, 0), &std::collections::HashSet::new());
        let down = toggle.iter().find(|i| i.label == "Move down").unwrap();
        assert!(!down.disabled);

        // Format submenus: present on paragraphs, absent on code.
        let labels: Vec<&str> = first.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Alignment"), "{labels:?}");
        assert!(labels.contains(&"Text color"), "{labels:?}");
        assert!(labels.contains(&"Highlight"), "{labels:?}");
        assert!(labels.contains(&"Font"), "{labels:?}");
        let code_doc = Document::from_blocks(vec![
            Block::new(BlockKind::Code, "fn main() {}"),
            Block::new(BlockKind::Math, "x^2"),
            Block::new(BlockKind::Table, ""),
        ]);
        let code_items = build_block_menu_items(&code_doc, &editor_core::Cursor::new(0, 0), &std::collections::HashSet::new());
        let code_labels: Vec<&str> = code_items.iter().map(|i| i.label.as_str()).collect();
        assert!(!code_labels.contains(&"Alignment"), "{code_labels:?}");
        assert!(!code_labels.contains(&"Text color"), "{code_labels:?}");
        assert!(!code_labels.contains(&"Font"), "{code_labels:?}");
        // Math/Table: color + highlight only.
        let math_items = build_block_menu_items(&code_doc, &editor_core::Cursor::new(1, 0), &std::collections::HashSet::new());
        let math_labels: Vec<&str> = math_items.iter().map(|i| i.label.as_str()).collect();
        assert!(math_labels.contains(&"Text color"), "{math_labels:?}");
        assert!(!math_labels.contains(&"Alignment"), "{math_labels:?}");
        let delete = first.iter().find(|i| i.label == "Delete").unwrap();
        assert!(delete.danger);
        assert!(delete.separator_before);
        assert_eq!(first[0].action, crate::BlockMenuAction::TurnIntoParent);
    }
}

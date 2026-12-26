//! Library tree: building the sidebar model, node activation,
//! creation/deletion/rename, and library search.
use super::*;

impl App {
    pub(crate) fn rebuild_library_tree(&mut self) {
        let before_nodes = self.tree_nodes.clone();
        let Some(dir) = self.library_dir.clone() else {
            self.finish_tree_rebuild(Vec::new(), &before_nodes);
            return;
        };
        let indexed_pages = if let Some(storage) = &self.storage {
            let db_path = storage.db_path().to_string_lossy().into_owned();
            storage
                .list_pages()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| !p.archived)
                .map(|p| templnote_storage::IndexedPage {
                    file_path: db_path.clone(),
                    page_id: p.id,
                    parent_id: p.parent_id,
                    title: p.title,
                    updated_at: p.updated_at,
                    revision: p.revision,
                    favorite: p.favorite,
                })
                .collect()
        } else {
            self.index
                .as_ref()
                .and_then(|index| index.list_pages().ok())
                .unwrap_or_default()
        };
        let db_page_ids = self
            .index
            .as_ref()
            .and_then(|index| index.database_page_ids().ok())
            .unwrap_or_default();
        let mut pages_by_file: HashMap<String, Vec<templnote_storage::IndexedPage>> =
            HashMap::new();
        for page in indexed_pages {
            pages_by_file
                .entry(page.file_path.clone())
                .or_default()
                .push(page);
        }

        fn add_page_forest(
            pages: &[templnote_storage::IndexedPage],
            depth: usize,
            expanded: &HashSet<String>,
            db_page_ids: &HashSet<String>,
            nodes: &mut Vec<TreeNode>,
            visited: &mut HashSet<String>,
        ) {
            let by_id: HashMap<&str, &templnote_storage::IndexedPage> =
                pages.iter().map(|p| (p.page_id.as_str(), p)).collect();
            // Children indexed once (sorted once): per-node scans
            // of the full page list made tree rebuilds O(P^2).
            let mut children_map: HashMap<&str, Vec<&templnote_storage::IndexedPage>> =
                HashMap::new();
            for p in pages {
                if let Some(parent) = &p.parent_id {
                    children_map.entry(parent.as_str()).or_default().push(p);
                }
            }
            for children in children_map.values_mut() {
                children.sort_by_cached_key(|p| p.title.to_lowercase());
            }
            fn push_page(
                page: &templnote_storage::IndexedPage,
                depth: usize,
                children_map: &HashMap<&str, Vec<&templnote_storage::IndexedPage>>,
                expanded: &HashSet<String>,
                db_page_ids: &HashSet<String>,
                nodes: &mut Vec<TreeNode>,
                visited: &mut HashSet<String>,
            ) {
                if !visited.insert(page.page_id.clone()) {
                    return;
                }
                let node_id = format!("page:{}:{}", page.file_path, page.page_id);
                let is_db = db_page_ids.contains(&page.page_id);
                let is_row = page
                    .parent_id
                    .as_ref()
                    .is_some_and(|parent| db_page_ids.contains(parent));
                let kind = if is_db {
                    TreeKind::DatabasePage {
                        file: PathBuf::from(&page.file_path),
                        page_id: page.page_id.clone(),
                    }
                } else if is_row {
                    TreeKind::RowPage {
                        file: PathBuf::from(&page.file_path),
                        page_id: page.page_id.clone(),
                    }
                } else {
                    TreeKind::Page {
                        file: PathBuf::from(&page.file_path),
                        page_id: page.page_id.clone(),
                    }
                };
                let title = if page.title.trim().is_empty() {
                    "Untitled"
                } else {
                    page.title.as_str()
                };
                let icon = if is_db {
                    "database"
                } else if is_row {
                    "table"
                } else {
                    "file-text"
                };
                let has_children = children_map.contains_key(page.page_id.as_str());
                nodes.push(TreeNode {
                    node_id: node_id.clone(),
                    label: title.to_owned(),
                    depth,
                    kind,
                    icon: Some(icon),
                    chevron_down: has_children.then_some(expanded.contains(&node_id)),
                    expandable: has_children,
                });
                if expanded.contains(&node_id)
                    && let Some(children) = children_map.get(page.page_id.as_str())
                {
                    for child in children {
                        push_page(
                            child,
                            depth + 1,
                            children_map,
                            expanded,
                            db_page_ids,
                            nodes,
                            visited,
                        );
                    }
                }
            }
            let mut roots: Vec<&templnote_storage::IndexedPage> = pages
                .iter()
                .filter(|p| {
                    p.parent_id
                        .as_ref()
                        .is_none_or(|parent| !by_id.contains_key(parent.as_str()))
                })
                .collect();
            roots.sort_by_cached_key(|p| p.title.to_lowercase());
            for root in roots {
                push_page(
                    root,
                    depth,
                    &children_map,
                    expanded,
                    db_page_ids,
                    nodes,
                    visited,
                );
            }
        }

        fn sorted_entries(current: &Path) -> Vec<PathBuf> {
            let Ok(read_dir) = std::fs::read_dir(current) else {
                return Vec::new();
            };
            let mut entries: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
            entries.sort_by_key(|p| {
                (
                    !p.is_dir(),
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default(),
                )
            });
            entries
        }

        fn walk_fs(
            current: &Path,
            depth: usize,
            expanded: &HashSet<String>,
            pages_by_file: &HashMap<String, Vec<templnote_storage::IndexedPage>>,
            db_page_ids: &HashSet<String>,
            nodes: &mut Vec<TreeNode>,
            visited_dirs: &mut HashSet<PathBuf>,
            prefetched: Option<Vec<PathBuf>>,
        ) {
            // Cycle + depth guard: a symlinked directory loop
            // under an expanded folder would otherwise recurse
            // until the path exceeds PATH_MAX (hundreds of frames).
            if depth > 32 {
                return;
            }
            let canonical = current
                .canonicalize()
                .unwrap_or_else(|_| current.to_path_buf());
            if !visited_dirs.insert(canonical) {
                return;
            }
            let entries = prefetched.unwrap_or_else(|| sorted_entries(current));
            for path in entries {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.starts_with('.') {
                    continue;
                }
                // Never follow symlinks (dirs or files): a planted
                // link would pull content from outside the library
                // into the tree (canonical visited tracking only
                // prevents cycles, not escapes), matching the
                // storage scanner which skips all symlinks.
                let is_symlink = path
                    .symlink_metadata()
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                if is_symlink {
                    continue;
                }
                if path.is_dir() {
                    if name == "attachments" {
                        continue;
                    }
                    let node_id = format!("dir:{}", path.display());
                    let is_open = expanded.contains(&node_id);
                    // Read each child directory once and pass the same
                    // listing into recursion if it is expanded.
                    let child_entries = sorted_entries(&path);
                    let has_visible = child_entries.iter().any(|entry_path| {
                        let entry_name = entry_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        !entry_name.starts_with('.')
                            && (entry_path.is_dir() && entry_name != "attachments"
                                || entry_path.extension().is_some_and(|ext| ext == "templ"))
                    });
                    nodes.push(TreeNode {
                        label: name.clone(),
                        depth,
                        kind: TreeKind::Folder(path.clone()),
                        icon: Some("folder"),
                        chevron_down: has_visible.then_some(is_open),
                        node_id: node_id.clone(),
                        expandable: has_visible,
                    });
                    if is_open && has_visible {
                        walk_fs(
                            &path,
                            depth + 1,
                            expanded,
                            pages_by_file,
                            db_page_ids,
                            nodes,
                            visited_dirs,
                            Some(child_entries),
                        );
                    }
                } else if path.file_name().is_some_and(|n| n == "workspace.db") {
                    let key = path.to_string_lossy().into_owned();
                    if let Some(pages) = pages_by_file.get(&key) {
                        let mut visited = HashSet::new();
                        add_page_forest(
                            pages,
                            depth,
                            expanded,
                            db_page_ids,
                            nodes,
                            &mut visited,
                        );
                    }
                } else if path.extension().is_some_and(|ext| ext == "templ") {
                    let node_id = format!("file:{}", path.display());
                    let is_open = expanded.contains(&node_id);
                    let key = path.to_string_lossy().into_owned();
                    let file_pages = pages_by_file.get(&key);
                    let has_children = file_pages.is_some_and(|pages| pages.len() > 1);
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| name.clone());
                    nodes.push(TreeNode {
                        label: stem,
                        depth,
                        kind: TreeKind::File(path.clone()),
                        icon: Some("file"),
                        chevron_down: has_children.then_some(is_open),
                        node_id: node_id.clone(),
                        expandable: has_children,
                    });
                    if is_open
                        && has_children
                        && let Some(pages) = file_pages
                    {
                        let mut visited = HashSet::new();
                        add_page_forest(
                            pages,
                            depth + 1,
                            expanded,
                            db_page_ids,
                            nodes,
                            &mut visited,
                        );
                    }
                }
            }
        }

        let expanded = self.expanded_nodes.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.tree_build_rx = Some(rx);
        let proxy = self.event_proxy.clone();
        std::thread::spawn(move || {
            let mut nodes = Vec::new();
            walk_fs(
                &dir,
                0,
                &expanded,
                &pages_by_file,
                &db_page_ids,
                &mut nodes,
                &mut HashSet::new(),
                None,
            );
            let _ = tx.send((nodes, before_nodes));
            if let Some(proxy) = proxy {
                let _ = proxy.send_event(AppUserEvent::TreeBuilt);
            }
        });
    }

    pub(crate) fn finish_tree_rebuild(&mut self, nodes: Vec<TreeNode>, before_nodes: &[TreeNode]) {
        self.tree_nodes = nodes;
        // Safety bound: expansion state for nodes deleted outside
        // the UI (external rm/mv) is pruned on delete/rename
        // paths; this cap keeps even those leaks finite.
        if self.expanded_nodes.len() > 8192 {
            self.expanded_nodes.clear();
        }
        if self
            .selected_node
            .as_ref()
            .is_none_or(|sel| !self.tree_nodes.iter().any(|n| &n.node_id == sel))
        {
            self.selected_node = self.tree_nodes.first().map(|n| n.node_id.clone());
        }
        self.ensure_selected_visible();
        self.register_tree_diff(before_nodes);
        self.sidebar_version += 1;
    }

    /// Diffs the tree before/after a rebuild and registers accordion
    /// animations: entering rows unfold (staggered) from their nearest
    /// surviving predecessor, survivors whose index shifted slide to
    /// their new slot, and vanished rows fold away briefly.
    fn register_tree_diff(&mut self, before: &[TreeNode]) {
        if before.is_empty() {
            return;
        }
        let before_ids: HashSet<&str> = before.iter().map(|n| n.node_id.as_str()).collect();
        let after_ids: HashSet<&str> = self.tree_nodes.iter().map(|n| n.node_id.as_str()).collect();
        let before_index: HashMap<&str, usize> = before
            .iter()
            .enumerate()
            .map(|(i, n)| (n.node_id.as_str(), i))
            .collect();
        let mut stagger = 0u64;
        // Nearest surviving predecessor tracked incrementally
        // (was a backward linear scan per entering row: O(N^2)
        // on large folder expansions).
        let mut last_survivor = 0usize;
        for (idx, node) in self.tree_nodes.iter().enumerate() {
            if !before_ids.contains(node.node_id.as_str()) {
                let anchor = last_survivor;
                let from_offset = (anchor as f32 - idx as f32) * SIDEBAR_ROW_H;
                self.row_anims.insert(
                    node.node_id.clone(),
                    RowAnim {
                        // Cap the stagger: unbounded, a 400-row
                        // expansion schedules ~10s of redraws for
                        // mostly invisible pending rows.
                        at: Instant::now() + Duration::from_millis(stagger.min(20) * 25),
                        alpha: Spring::new(0.0, 1.0, 300.0, 30.0),
                        y: Spring::new(from_offset, 0.0, 260.0, 30.0),
                    },
                );
                stagger += 1;
                self.departing_rows
                    .retain(|dep| dep.node_id != node.node_id);
            }
            if before_ids.contains(node.node_id.as_str()) {
                last_survivor = idx;
            }
            if let Some(&old_idx) = before_index.get(node.node_id.as_str())
                && old_idx != idx
            {
                let from_offset = (old_idx as f32 - idx as f32) * SIDEBAR_ROW_H;
                match self.row_anims.get_mut(&node.node_id) {
                    Some(anim) => {
                        anim.y.value += from_offset;
                        anim.y.retarget(0.0);
                        anim.alpha.retarget(1.0);
                    }
                    None => {
                        self.row_anims.insert(
                            node.node_id.clone(),
                            RowAnim {
                                at: Instant::now(),
                                alpha: Spring::new(1.0, 1.0, 300.0, 30.0),
                                y: Spring::new(from_offset, 0.0, 260.0, 30.0),
                            },
                        );
                    }
                }
            }
        }
        let after_index: HashMap<&str, usize> = self
            .tree_nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.node_id.as_str(), i))
            .collect();
        let mut last_survivor = (0usize, 0usize);
        for (old_idx, node) in before.iter().enumerate() {
            if let Some(&new_idx) = after_index.get(node.node_id.as_str()) {
                last_survivor = (old_idx, new_idx);
                continue;
            }
            if !after_ids.contains(node.node_id.as_str()) {
                let (pred_old, pred_new) = last_survivor;
                // Start where the row was (its old slot relative to
                // the surviving predecessor) and fold up into the
                // parent while fading — the reverse of the unfold.
                let start_frac = pred_new as f32 + (old_idx - pred_old) as f32;
                self.departing_rows
                    .retain(|dep| dep.node_id != node.node_id);
                self.departing_rows.push(DepartingRow {
                    frac: start_frac,
                    node_id: node.node_id.clone(),
                    label: node.label.clone(),
                    depth: node.depth,
                    icon: node.icon,
                    chevron_down: node.chevron_down,
                    selected: self.selected_node.as_ref() == Some(&node.node_id),
                    alpha: Spring::new(1.0, 0.0, 300.0, 30.0),
                    y: Spring::new(
                        0.0,
                        (pred_new as f32 - start_frac) * SIDEBAR_ROW_H,
                        260.0,
                        30.0,
                    ),
                });
            }
        }
    }

    pub(crate) fn ensure_selected_visible(&mut self) {
        self.ensure_selected_visible_for(PanelSide::Left);
    }

    pub(crate) fn selected_row_position(&self, side: PanelSide) -> Option<usize> {
        let item = match side {
            PanelSide::Left => self.left_panel.item,
            PanelSide::Right => self.right_panel.item,
        };
        if item == Some(PanelItem::Outline) {
            let path = Self::outline_path_from_node(self.selected_node.as_ref()?)?;
            self.heading_block_indices().iter().position(|&b| b == path)
        } else if matches!(item, Some(PanelItem::Properties | PanelItem::Backlinks)) {
            let item = item.unwrap();
            let selected = self.selected_node.as_ref()?;
            self.inspector_row_ids(item)
                .iter()
                .position(|id| id == selected)
        } else {
            self.selected_index()
        }
    }

    /// Maximum panel scroll offset for the side's current item.
    pub(crate) fn panel_max_scroll(&self, side: PanelSide) -> f32 {
        let item = match side {
            PanelSide::Left => self.left_panel.item,
            PanelSide::Right => self.right_panel.item,
        };
        let rows = match item {
            Some(PanelItem::Outline) => self.heading_block_indices().len(),
            Some(PanelItem::FileExplorer) => self.tree_nodes.len(),
            Some(p @ (PanelItem::Properties | PanelItem::Backlinks)) => {
                self.inspector_row_ids(p).len()
            }
            None => 0,
        };
        let action_h = if side == PanelSide::Left {
            renderer::PANEL_ACTION_ROW_H
        } else {
            0.0
        };
        let view_h = (self.logical_window_height()
            - renderer::TOOLBAR_H
            - renderer::PANEL_HEADER_H
            - action_h)
            .max(100.0);
        ((rows as f32 * SIDEBAR_ROW_H + 8.0) - view_h).max(0.0)
    }

    /// Smoothly scrolls a panel to `target` (spring-animated;
    /// velocity-preserving retargets on repeated calls).
    pub(crate) fn set_panel_scroll_target(&mut self, side: PanelSide, target: f32) {
        // No clamp here (overscroll targets are legal display
        // values); callers clamp or rubberize as appropriate.
        let (scroll, spring) = match side {
            PanelSide::Left => (&mut self.sidebar_scroll, &mut self.sidebar_scroll_spring),
            PanelSide::Right => (&mut self.right_scroll, &mut self.right_scroll_spring),
        };
        match spring {
            Some(spring) => {
                // New input retakes control from bounce tuning.
                spring.stiffness = 260.0;
                spring.damping = 36.0;
                spring.retarget(target)
            }
            None => *spring = Some(Spring::new(*scroll, target, 260.0, 36.0)),
        }
    }

    /// Current (target) scroll offset of a panel.
    pub(crate) fn panel_scroll_target(&self, side: PanelSide) -> f32 {
        match side {
            PanelSide::Left => self
                .sidebar_scroll_spring
                .as_ref()
                .map_or(self.sidebar_scroll, |spring| spring.target),
            PanelSide::Right => self
                .right_scroll_spring
                .as_ref()
                .map_or(self.right_scroll, |spring| spring.target),
        }
    }

    /// Nudges a panel's scroll target by `delta` pixels, with
    /// rubber-band resistance past either end (matching the
    /// document scroll spring).
    pub(crate) fn queue_panel_scroll(&mut self, side: PanelSide, delta: f32) {
        match side {
            PanelSide::Left => self.last_left_scroll_input = Some(Instant::now()),
            PanelSide::Right => self.last_right_scroll_input = Some(Instant::now()),
        }
        let max = self.panel_max_scroll(side);
        let target = renderer::rubberize_target(self.panel_scroll_target(side), delta, max);
        self.set_panel_scroll_target(side, target);
    }

    /// Routes a wheel event to a side panel when the pointer is over
    /// one. Returns true if the event was consumed by a panel.
    pub(crate) fn queue_panel_scroll_at_pointer(&mut self, delta: MouseScrollDelta) -> bool {
        let (mx, my) = self.logical_mouse_pos();
        if my < renderer::TOOLBAR_H {
            return false;
        }
        let scale = self.renderer.as_ref().map_or(1.0, |r| r.scale());
        let delta_px = match delta {
            MouseScrollDelta::LineDelta(_, y) => -y * 30.0,
            MouseScrollDelta::PixelDelta(pos) => -(pos.y as f32) / scale,
        };
        if self.left_panel.open && mx < self.effective_panel_width(PanelSide::Left) {
            self.queue_panel_scroll(PanelSide::Left, delta_px);
            return true;
        }
        let right_w = self.effective_panel_width(PanelSide::Right);
        if self.right_panel.open && right_w > 0.0 && mx >= self.logical_window_width() - right_w {
            self.queue_panel_scroll(PanelSide::Right, delta_px);
            return true;
        }
        false
    }

    pub(crate) fn ensure_selected_visible_for(&mut self, side: PanelSide) {
        let Some(index) = self.selected_row_position(side) else {
            return;
        };
        let row_h = SIDEBAR_ROW_H;
        // Rows live below the header (and the Explorer action
        // row on the left), starting 8px under them.
        let action_h = if side == PanelSide::Left {
            renderer::PANEL_ACTION_ROW_H
        } else {
            0.0
        };
        let view_h = (self.logical_window_height()
            - renderer::TOOLBAR_H
            - renderer::PANEL_HEADER_H
            - action_h)
            .max(100.0);
        let y = index as f32 * row_h + 8.0;
        let scroll = self.panel_scroll_target(side);
        // Always center the selected row in the viewport.
        let target = (y + row_h * 0.5 - view_h * 0.5).clamp(0.0, self.panel_max_scroll(side));
        if (target - scroll).abs() > 0.01 {
            self.set_panel_scroll_target(side, target);
        }
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        let selected = self.selected_node.as_ref()?;
        self.tree_nodes.iter().position(|n| &n.node_id == selected)
    }

    pub(crate) fn visible_tree_rows(&self, scroll: f32) -> Vec<SidebarRowView> {
        let row_h = SIDEBAR_ROW_H;
        let mut merged: Vec<(f32, SidebarRowView)> = Vec::new();
        // Window before building: with no departing rows the list
        // is already index-ordered, so slice by scroll position
        // (with margin) instead of building + sorting every node
        // per frame; the exact y-filter below still applies.
        let windowed = self.departing_rows.is_empty();
        let start = if windowed {
            (((scroll - 120.0) / row_h).floor() as i64).max(0) as usize
        } else {
            0
        };
        for (i, node) in self.tree_nodes.iter().enumerate().skip(start) {
            if windowed && merged.len() >= 160 {
                break;
            }
            let (alpha, y_offset) = self.row_anim_values(&node.node_id);
            // The sidebar rename editor shows its live buffer
            // (with gliding caret) in place of the node label.
            let (label, caret) = match &self.sidebar_edit {
                Some(edit) if edit.node_id == node.node_id => (
                    edit.buffer.clone(),
                    Some(RowCaret {
                        byte: edit.caret.min(edit.buffer.len()),
                        offset: self.rename_glide.offset,
                        kind: RowCaretKind::Rename,
                        style: edit.vim.caret_style(),
                        sel: edit.sel,
                        flash: self.field_flash(FieldKind::Rename),
                    }),
                ),
                _ => (node.label.clone(), None),
            };
            merged.push((
                i as f32,
                SidebarRowView {
                    node_id: node.node_id.clone(),
                    label,
                    depth: node.depth,
                    y: i as f32 * row_h - scroll
                        + renderer::TOOLBAR_H
                        + renderer::PANEL_HEADER_H
                        + renderer::PANEL_ACTION_ROW_H
                        + 8.0,
                    selected: self.selected_node.as_ref() == Some(&node.node_id),
                    icon: node.icon,
                    chevron_down: node.chevron_down,
                    chevron_p: self.chevron_p_for(&node.node_id, node.chevron_down),
                    hovered: false,
                    hover_p: 0.0,
                    alpha,
                    y_offset,
                    deletable: true,
                    caret,
                },
            ));
        }
        for dep in &self.departing_rows {
            let alpha = dep.alpha.value.clamp(0.0, 1.0);
            if alpha <= 0.001 {
                continue;
            }
            merged.push((
                dep.frac,
                SidebarRowView {
                    node_id: dep.node_id.clone(),
                    label: dep.label.clone(),
                    depth: dep.depth,
                    y: dep.frac * row_h - scroll
                        + renderer::TOOLBAR_H
                        + renderer::PANEL_HEADER_H
                        + renderer::PANEL_ACTION_ROW_H
                        + 8.0,
                    selected: dep.selected,
                    icon: dep.icon,
                    chevron_down: dep.chevron_down,
                    chevron_p: self.chevron_p_for(&dep.node_id, dep.chevron_down),
                    hovered: false,
                    hover_p: 0.0,
                    alpha,
                    y_offset: dep.y.value,
                    deletable: false,
                    caret: None,
                },
            ));
        }
        if windowed {
            // Already in index order (departing rows absent).
        } else {
            merged.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        }
        merged
            .into_iter()
            .map(|(_, row)| row)
            .filter(|row| {
                row.y > renderer::TOOLBAR_H - 100.0 && row.y < renderer::TOOLBAR_H + 900.0
            })
            .take(120)
            .collect()
    }

    /// Chevron flip progress for a node (anim value if flipping,
    /// else the settled state from `chevron_down`).
    fn chevron_p_for(&self, node_id: &str, down: Option<bool>) -> f32 {
        if let Some(spring) = self.chevron_anims.get(node_id) {
            return spring.value.clamp(0.0, 1.0);
        }
        match down {
            Some(true) => 1.0,
            _ => 0.0,
        }
    }

    /// Current (alpha, y_offset) for an entering row's animation.
    fn row_anim_values(&self, node_id: &str) -> (f32, f32) {
        match self.row_anims.get(node_id) {
            Some(anim) if Instant::now() >= anim.at => {
                (anim.alpha.value.clamp(0.0, 1.0), anim.y.value)
            }
            Some(anim) => (0.0, anim.y.value),
            None => (1.0, 0.0),
        }
    }

    /// Toggles expansion with accordion animation: newly revealed
    /// rows unfold from the parent with a stagger; disappearing rows
    /// are retained briefly as they fold back into the parent.
    pub(crate) fn toggle_expand(&mut self, node_id: &str) {
        let was_expanded = self.expanded_nodes.contains(node_id);
        if !self.expanded_nodes.insert(node_id.to_owned()) {
            self.expanded_nodes.remove(node_id);
        }
        let target = if was_expanded { 0.0 } else { 1.0 };
        match self.chevron_anims.get_mut(node_id) {
            Some(spring) => spring.retarget(target),
            None => {
                self.chevron_anims.insert(
                    node_id.to_owned(),
                    Spring::new(if was_expanded { 1.0 } else { 0.0 }, target, 300.0, 28.0),
                );
            }
        }
        self.rebuild_library_tree();
    }

    pub(crate) fn activate_node(&mut self, node_id: &str) {
        let Some(node) = self
            .tree_nodes
            .iter()
            .find(|n| n.node_id == node_id)
            .cloned()
        else {
            return;
        };
        match node.kind {
            TreeKind::Folder(_) => {
                if node.expandable {
                    self.toggle_expand(node_id);
                }
            }
            TreeKind::File(path) => {
                if node.expandable && self.expanded_nodes.contains(node_id) {
                    self.toggle_expand(node_id);
                    return;
                }
                if node.expandable {
                    self.toggle_expand(node_id);
                }
                self.open_storage_at(path);
                self.rebuild_library_tree();
            }
            TreeKind::Page { file, page_id }
            | TreeKind::DatabasePage { file, page_id }
            | TreeKind::RowPage { file, page_id } => {
                let current_path = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
                if current_path.as_deref() != Some(file.as_path()) {
                    self.open_storage_at(file);
                }
                self.switch_to_page(&page_id);
            }
        }
    }

    /// Explorer create-file icon: new .templ document in the
    /// currently selected folder (or its parent folder for
    /// file/page selections; library root when nothing is
    /// selected), opened with inline rename started.
    pub(crate) fn create_file_from_explorer(&mut self) {
        let Some(dir) = self.sidebar_context_dir() else {
            return;
        };
        self.create_document_in(dir);
    }

    /// Explorer create-folder icon / Ctrl+Shift+N: folders are
    /// root-only — always created at the library root, never
    /// nested inside another folder.
    pub(crate) fn create_folder_at_root(&mut self) {
        let Some(root) = self.library_dir.clone() else {
            return;
        };
        self.create_folder_in(root);
    }

    pub(crate) fn create_document_in(&mut self, dir: PathBuf) {
        let mut candidate = dir.join("Untitled.templ");
        let mut counter = 2u32;
        while candidate.exists() {
            candidate = dir.join(format!("Untitled-{counter}.templ"));
            counter += 1;
        }
        if self.open_storage_at(candidate.clone()) {
            self.rebuild_library_tree();
            let node_id = format!("file:{}", candidate.display());
            self.selected_node = Some(node_id.clone());
            self.sidebar_version += 1;
            // Inline rename right away (like folder creation):
            // the buffer is the file stem; committing renames
            // the .templ file (and the page title follows via
            // the normal rename propagation for the open file).
            if self.begin_modal_field() {
                self.rename_glide.clear();
                let stem = candidate
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Untitled".to_owned());
                let caret = stem.len();
                self.sidebar_edit = Some(SidebarEditState {
                    node_id,
                    buffer: stem,
                    caret,
                    sel: None,
                    history: FieldHistory::default(),
                    vim: app_fields::FieldVim::new(false),
                });
            }
        }
    }

    /// Tree file drag motion: past a threshold the row lifts
    /// into the GPU-captured ghost (shared drag springs with
    /// the block gutter drag); the drop target under the
    /// pointer (folder row highlighted, dwell auto-expands,
    /// empty panel area = root) is tracked live.
    pub(crate) fn handle_tree_drag_motion(&mut self, lx: f32, ly: f32) {
        // Snapshot drag fields first (scoped borrows throughout,
        // so self method calls below never fight the drag borrow).
        let (start_x, start_y, row_rect, was_dragging) = {
            let Some(d) = &self.tree_drag else {
                return;
            };
            (d.start_x, d.start_y, d.row_rect, d.dragging)
        };
        let mut grab_x = self.tree_drag.as_ref().map_or(0.0, |d| d.grab_offset_x);
        let mut grab_y = self.tree_drag.as_ref().map_or(0.0, |d| d.grab_offset_y);
        if !was_dragging {
            if (lx - start_x).abs() < 4.0 && (ly - start_y).abs() < 4.0 {
                return;
            }
            grab_y = start_y - row_rect.1;
            let (rx, ry, rw, rh) = row_rect;
            if let Some(renderer) = &mut self.renderer {
                renderer.begin_drag_capture_rect(rx, ry, rx + rw, ry + rh);
                let (cap_x, _, _, _) = renderer.drag_capture_rect();
                grab_x = start_x - cap_x;
            }
            if let Some(d) = &mut self.tree_drag {
                d.dragging = true;
                d.grab_offset_y = grab_y;
                d.grab_offset_x = grab_x;
            }
            // Cancel any in-flight panel spring: from here the
            // drag drives panel scroll directly (clamped), so
            // no spring overshoot can creep in mid-drag.
            if let Some(s) = self.sidebar_scroll_spring.take() {
                let max = self.panel_max_scroll(PanelSide::Left);
                self.sidebar_scroll = s.value.clamp(0.0, max);
            }
            self.drag_float = Some(Spring::new(row_rect.1, row_rect.1, 650.0, 40.0));
            self.drag_float_x = Some(Spring::new(0.0, 0.0, 650.0, 40.0));
            if let Some(window) = &self.window {
                window.set_cursor(winit::window::CursorIcon::Grabbing);
            }
        }
        if let Some(f) = &mut self.drag_float {
            f.retarget((ly - grab_y).max(0.0));
        }
        let cap = self
            .renderer
            .as_ref()
            .map_or((0.0, 0.0, 0.0, 0.0), |r| r.drag_capture_rect());
        let win_w = self.logical_window_width();
        let desired_x = (lx - grab_x - cap.0).clamp(-cap.0, (win_w - cap.0 - cap.2).max(-cap.0));
        if let Some(f) = &mut self.drag_float_x {
            f.retarget(desired_x);
        }
        // NOTE: no edge autoscroll here — during a tree drag the
        // panel scrolls by direct clamped offset from
        // update_animations (steady rate, no spring/rubber at
        // all), so it can't race ahead or bounce at the ends.
        let panel_w = self.effective_panel_width(PanelSide::Left);
        let view_top =
            renderer::TOOLBAR_H + renderer::PANEL_HEADER_H + renderer::PANEL_ACTION_ROW_H;
        // Resolve the drop target under the pointer.
        let mut target: Option<TreeDropTarget> = None;
        let mut target_node: Option<String> = None;
        if lx < panel_w && ly >= view_top {
            let hit = self
                .renderer
                .as_ref()
                .and_then(|r| r.sidebar_at_point(lx, ly));
            match hit {
                Some(node_id) => {
                    let kind = self
                        .tree_nodes
                        .iter()
                        .find(|n| n.node_id == node_id)
                        .map(|n| n.kind.clone());
                    match kind {
                        Some(TreeKind::Folder(path)) => {
                            target = Some(TreeDropTarget::Folder(path));
                            target_node = Some(node_id);
                        }
                        _ => target = Some(TreeDropTarget::Root),
                    }
                }
                None => target = Some(TreeDropTarget::Root),
            }
        }
        // Dwell-to-expand on a collapsed folder target (~700ms).
        let hover_since = self.tree_drag.as_ref().and_then(|d| d.hover_since.clone());
        match (&target, &hover_since) {
            (Some(TreeDropTarget::Folder(path)), Some((hp, since)))
                if hp == path && since.elapsed() > Duration::from_millis(700) =>
            {
                let dir_id = format!("dir:{}", path.display());
                if self.expanded_nodes.insert(dir_id) {
                    self.rebuild_library_tree();
                }
                if let Some(d) = &mut self.tree_drag {
                    d.hover_since = None;
                }
            }
            (Some(TreeDropTarget::Folder(path)), _) => {
                if hover_since.as_ref().is_none_or(|(hp, _)| hp != path)
                    && let Some(d) = &mut self.tree_drag
                {
                    d.hover_since = Some((path.clone(), Instant::now()));
                }
            }
            _ => {
                if let Some(d) = &mut self.tree_drag {
                    d.hover_since = None;
                }
            }
        }
        if let Some(d) = &mut self.tree_drag {
            d.target = target;
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.set_tree_drop_target(target_node);
        }
        self.request_redraw();
    }

    /// Tree drag released: a plain click activates the file
    /// (same as a row click); a completed drag moves the file
    /// to the resolved target folder/root.
    pub(crate) fn handle_tree_drag_release(&mut self) {
        let Some(drag) = self.tree_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.set_tree_drop_target(None);
            renderer.end_drag_capture();
        }
        self.drag_float = None;
        self.drag_float_x = None;
        if let Some(window) = &self.window {
            window.set_cursor(winit::window::CursorIcon::Default);
        }
        if !drag.dragging {
            self.selected_node = Some(drag.node_id.clone());
            self.panel_focus = PanelFocus::Left;
            self.sidebar_version += 1;
            self.activate_node(&drag.node_id);
            self.request_redraw();
            return;
        }
        let Some(target) = drag.target else {
            self.request_redraw();
            return;
        };
        let Some(root) = self.library_dir.clone() else {
            return;
        };
        let target_dir = match target {
            TreeDropTarget::Folder(path) => path,
            TreeDropTarget::Root => root,
        };
        self.move_tree_file(&drag.path, &target_dir);
        self.request_redraw();
    }

    /// Esc during a tree drag: abandon it (no move, no click).
    pub(crate) fn cancel_tree_drag(&mut self) {
        let Some(_drag) = self.tree_drag.take() else {
            return;
        };
        if let Some(renderer) = &mut self.renderer {
            renderer.set_tree_drop_target(None);
            renderer.end_drag_capture();
        }
        self.drag_float = None;
        self.drag_float_x = None;
        if let Some(window) = &self.window {
            window.set_cursor(winit::window::CursorIcon::Default);
        }
        self.request_redraw();
    }

    /// Moves a .templ file into `target_dir` (name auto-uniquified
    /// on collision). The currently-open file goes through the
    /// close→rename-trio→reopen machinery so the editor never
    /// loses it; other files rename their trio on disk directly.
    fn move_tree_file(&mut self, src: &Path, target_dir: &Path) {
        if src.parent() == Some(target_dir) {
            return;
        }
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned());
        let dest = crate::app_links::unique_templ_path(target_dir, &stem, src);
        if dest == src {
            return;
        }
        let is_open = self.storage.as_ref().is_some_and(|s| s.db_path() == src);
        if is_open {
            self.rename_open_file(src, &dest);
            let now_path = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
            if now_path.as_deref() != Some(dest.as_path()) {
                return; // rolled back inside rename_open_file
            }
        } else {
            if let Err(e) = std::fs::rename(src, &dest) {
                eprintln!(
                    "Failed to move {} -> {}: {e}",
                    src.display(),
                    dest.display()
                );
                return;
            }
            for suffix in ["-wal", "-shm"] {
                let old_side = PathBuf::from(format!("{}{suffix}", src.to_string_lossy()));
                if old_side.exists() {
                    let new_side = PathBuf::from(format!("{}{suffix}", dest.to_string_lossy()));
                    if let Err(e) = std::fs::rename(&old_side, &new_side) {
                        eprintln!("Failed to move sidecar {}: {e}", old_side.display());
                    }
                }
            }
            if let Some(index) = &mut self.index {
                let _ = index.remove_file(src);
                if let Err(e) = index.refresh_file(&dest) {
                    eprintln!("refresh_file failed: {e}");
                }
            }
        }
        self.expanded_nodes
            .insert(format!("dir:{}", target_dir.display()));
        self.remap_expanded_prefix(src, &dest);
        self.rebuild_library_tree();
        self.selected_node = Some(format!("file:{}", dest.display()));
        self.sidebar_version += 1;
    }

    pub(crate) fn create_folder_in(&mut self, parent: PathBuf) {
        let mut candidate = parent.join("Untitled");
        let mut counter = 2u32;
        while candidate.exists() {
            candidate = parent.join(format!("Untitled-{counter}"));
            counter += 1;
        }
        if std::fs::create_dir(&candidate).is_ok() {
            self.rebuild_library_tree();
            let node_id = format!("dir:{}", candidate.display());
            self.selected_node = Some(node_id.clone());
            self.expanded_nodes
                .insert(format!("dir:{}", parent.display()));
            if self.begin_modal_field() {
                self.rename_glide.clear();
                let buffer = "Untitled".to_owned();
                let caret = buffer.len();
                self.sidebar_edit = Some(SidebarEditState {
                    node_id,
                    buffer,
                    caret,
                    sel: None,
                    history: FieldHistory::default(),
                    vim: app_fields::FieldVim::new(false),
                });
            }
            self.sidebar_version += 1;
        }
    }

    /// Remaps expansion-state node ids after a folder/file rename
    /// so the renamed subtree keeps its expanded/collapsed state
    /// (and stale old-path ids don't linger in the set).
    fn remap_expanded_prefix(&mut self, old: &Path, new: &Path) {
        let old_s = old.display().to_string();
        let new_s = new.display().to_string();
        let remapped: HashSet<String> = self
            .expanded_nodes
            .iter()
            .map(|id| {
                for pfx in ["dir:", "file:"] {
                    if let Some(rest) = id.strip_prefix(pfx) {
                        if rest == old_s {
                            return format!("{pfx}{new_s}");
                        }
                        if let Some(suf) = rest.strip_prefix(&format!("{old_s}/")) {
                            return format!("{pfx}{new_s}/{suf}");
                        }
                    }
                }
                if let Some(rest) = id.strip_prefix("page:")
                    && let Some(suf) = rest.strip_prefix(&format!("{old_s}:"))
                {
                    return format!("page:{new_s}:{suf}");
                }
                id.clone()
            })
            .collect();
        self.expanded_nodes = remapped;
    }

    /// Removes every in-memory trace of deleted pages/files:
    /// saved per-page views, back/forward history, dangling
    /// selections. Validity is read from the (already purged)
    /// index, so anything deleted stops existing everywhere.
    pub(crate) fn purge_deleted_traces(&mut self) {
        let valid: HashSet<(PathBuf, String)> = match &self.index {
            Some(index) => match index.list_pages() {
                Ok(pages) => pages
                    .into_iter()
                    .map(|p| (PathBuf::from(p.file_path), p.page_id))
                    .collect(),
                Err(_) => return,
            },
            None => return,
        };
        self.page_views.retain(|key, _| valid.contains(key));
        self.page_view_order.retain(|key| valid.contains(key));
        let keep =
            |entry: &HistoryEntry| valid.contains(&(entry.file.clone(), entry.page_id.clone()));
        self.history_back.retain(keep);
        self.history_forward.retain(keep);
        if self
            .selected_node
            .as_ref()
            .is_some_and(|sel| !self.tree_nodes.iter().any(|n| &n.node_id == sel))
        {
            self.selected_node = None;
        }
        if let Some(page_id) = self.page_id.clone()
            && let Some(storage) = &self.storage
        {
            let key = (storage.db_path().to_path_buf(), page_id);
            if !valid.contains(&key) {
                self.page_id = None;
            }
        }
    }

    pub(crate) fn delete_node(&mut self, node_id: &str) {
        let Some(node) = self
            .tree_nodes
            .iter()
            .find(|n| n.node_id == node_id)
            .cloned()
        else {
            return;
        };
        let prune_path: Option<PathBuf> = match &node.kind {
            TreeKind::Folder(p) | TreeKind::File(p) => Some(p.clone()),
            _ => None,
        };
        let buffer_prune_path = prune_path
            .as_ref()
            .map(|path| std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
        // File whose index rows need a forced refresh after an
        // in-file page delete.
        let refresh_file = match &node.kind {
            TreeKind::Page { file, .. }
            | TreeKind::DatabasePage { file, .. }
            | TreeKind::RowPage { file, .. } => Some(file.clone()),
            _ => None,
        };
        // Whether anything was actually deleted (drives trace
        // purging; a failed trash move changes nothing).
        let mut purged = false;
        match node.kind.clone() {
            TreeKind::Folder(path) | TreeKind::File(path) => {
                let Some(library) = self.library_dir.clone() else {
                    return;
                };
                let is_folder = path.is_dir();
                // Deleting the open file (or a folder containing it)
                // closes the document and reopens another page.
                // Drop the storage connection FIRST so SQLite
                // checkpoints/closes cleanly before the move.
                let closes_doc = self
                    .storage
                    .as_ref()
                    .is_some_and(|s| s.db_path().starts_with(&path));
                if closes_doc {
                    self.storage = None;
                    self.page_id = None;
                    self.save_deadline = None;
                }
                // Move to the SYSTEM trash (freedesktop): the main
                // item plus any SQLite `-wal`/`-shm` sidecars, so
                // no content of the deleted file lingers beside
                // whatever later reuses the path. There is no
                // app-private trash folder.
                let mut targets = vec![path.clone()];
                for suffix in ["-wal", "-shm"] {
                    let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
                    if sidecar.exists() {
                        targets.push(sidecar);
                    }
                }
                let mut main_moved = false;
                for (i, target) in targets.iter().enumerate() {
                    match templnote_storage::move_to_system_trash(target) {
                        Ok(_) => {
                            if i == 0 {
                                main_moved = true;
                            }
                        }
                        Err(e) => {
                            eprintln!("move_to_system_trash({}): {e}", target.display());
                            if i == 0 {
                                break;
                            }
                        }
                    }
                }
                if main_moved {
                    purged = true;
                    let active_file = self
                        .active_buffer_index()
                        .and_then(|idx| self.open_buffers.get(idx))
                        .map(|buffer| buffer.file.clone());
                    self.open_buffers.retain(|buffer| {
                        !buffer_prune_path
                            .as_ref()
                            .is_some_and(|deleted| buffer.file.starts_with(deleted))
                    });
                    self.active_buffer = active_file.and_then(|file| {
                        self.open_buffers
                            .iter()
                            .position(|buffer| buffer.file == file)
                    });
                    // Synchronous index purge: search/recent must
                    // stop showing the item NOW, not whenever a
                    // watcher event happens to land.
                    if let Some(index) = &mut self.index {
                        let result = if is_folder {
                            index.remove_tree(&path)
                        } else {
                            index.remove_file(&path)
                        };
                        if let Err(e) = result {
                            eprintln!("index purge failed: {e}");
                        }
                    }
                    if closes_doc {
                        if let Some(fallback) = initial_from_library(&library) {
                            let page_id = Workspace::open(&fallback)
                                .ok()
                                .and_then(|storage| app_home::preferred_existing_page(&storage));
                            if let Some(page_id) = page_id {
                                self.open_storage_at_page(fallback, Some(&page_id));
                            } else {
                                self.enter_home();
                            }
                        } else {
                            self.enter_home();
                        }
                    }
                } else if closes_doc {
                    // The move failed: reopen the untouched file
                    // so the session is exactly as it was.
                    self.open_storage_at(path.clone());
                } else {
                    return;
                }
            }
            TreeKind::Page { file, page_id }
            | TreeKind::DatabasePage { file, page_id }
            | TreeKind::RowPage { file, page_id } => {
                let is_current_file = self
                    .storage
                    .as_ref()
                    .is_some_and(|s| s.db_path() == file.as_path());
                if is_current_file {
                    let is_current_page = self.page_id.as_deref() == Some(page_id.as_str());
                    if let Some(storage) = &mut self.storage {
                        match storage.delete_page(&page_id) {
                            Ok(true) => purged = true,
                            Ok(false) => {}
                            Err(e) => eprintln!("delete_page failed: {e}"),
                        }
                    }
                    if is_current_page {
                        let fallback = self
                            .storage
                            .as_ref()
                            .and_then(app_home::preferred_existing_page);
                        if let Some(page_id) = fallback {
                            self.switch_to_page(&page_id);
                        } else {
                            if let Some(index) = self.active_buffer_index() {
                                self.open_buffers.remove(index);
                                self.active_buffer = None;
                                if self.buffer_start > index {
                                    self.buffer_start -= 1;
                                }
                                if let Some(stop) = self.watcher_stop.take() {
                                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                                self.watcher_thread = None;
                                self.watched_db_path = None;
                                self.storage = None;
                                self.page_id = None;
                                if self.open_buffers.is_empty() {
                                    self.enter_home();
                                } else {
                                    self.switch_buffer(index.min(self.open_buffers.len() - 1));
                                }
                            } else {
                                self.enter_home();
                            }
                        }
                    }
                } else if let Ok(mut ws) = Workspace::open(&file) {
                    match ws.delete_page(&page_id) {
                        Ok(true) => purged = true,
                        Ok(false) => {}
                        Err(e) => eprintln!("Failed to delete page {page_id}: {e}"),
                    }
                }
            }
        }
        // Prune expansion state for the deleted subtree so
        // `expanded_nodes` cannot grow without bound over a
        // long session of expand/delete cycles.
        self.expanded_nodes.retain(|id| id != node_id);
        if let Some(p) = &prune_path {
            let ps = p.display().to_string();
            self.expanded_nodes.retain(|id| {
                !(id.starts_with(&format!("dir:{ps}"))
                    || id.starts_with(&format!("file:{ps}"))
                    || id.starts_with(&format!("page:{ps}:")))
            });
        }
        // Forced index refresh for the file a page was deleted
        // from (filesystem deletions were already purged above),
        // before rebuilding so the entry disappears immediately
        // instead of reappearing from stale index rows.
        if purged
            && let Some(file) = &refresh_file
            && let Some(index) = &mut self.index
            && let Err(e) = index.refresh_file(file)
        {
            eprintln!("refresh_file failed: {e}");
        }
        self.rebuild_library_tree();
        if purged {
            self.purge_deleted_traces();
            self.refresh_inspector();
        }
    }

    pub(crate) fn commit_sidebar_rename(&mut self) {
        let Some(edit) = self.sidebar_edit.take() else {
            return;
        };
        let name = edit.buffer.trim().to_owned();
        if name.is_empty() {
            return;
        }
        // The rename target must be a single path component:
        // separators, "..", or absolute names would move the
        // item out of its parent (and fs::rename would silently
        // replace an existing destination).
        let is_single_component = {
            let p = std::path::Path::new(&name);
            p.components().count() == 1
                && matches!(p.components().next(), Some(std::path::Component::Normal(_)))
        };
        if !is_single_component {
            eprintln!("Refusing rename with non-simple name: {name:?}");
            return;
        }
        let Some(node) = self
            .tree_nodes
            .iter()
            .find(|n| n.node_id == edit.node_id)
            .cloned()
        else {
            return;
        };
        match node.kind {
            TreeKind::Folder(path) => {
                if let Some(parent) = path.parent() {
                    let new_path = parent.join(&name);
                    if new_path != path && new_path.symlink_metadata().is_ok() {
                        eprintln!("Refusing folder rename onto existing path: {name:?}");
                        return;
                    }
                    match std::fs::rename(&path, &new_path) {
                        Ok(()) => self.remap_expanded_prefix(&path, &new_path),
                        Err(e) => eprintln!("Failed to rename folder {}: {e}", path.display()),
                    }
                }
            }
            TreeKind::File(path) => {
                if let Some(parent) = path.parent() {
                    let new_name = if name.ends_with(".templ") {
                        name.clone()
                    } else {
                        format!("{name}.templ")
                    };
                    let new_path = parent.join(&new_name);
                    if new_path != path && new_path.symlink_metadata().is_ok() {
                        eprintln!("Refusing file rename onto existing path: {new_name:?}");
                        return;
                    }
                    let is_current_file = self
                        .storage
                        .as_ref()
                        .is_some_and(|s| s.db_path() == path.as_path());
                    if is_current_file && new_path != path {
                        // Currently-open file (e.g. just created
                        // via the Explorer create icon): full
                        // propagation — page title follows the
                        // typed name and the DB trio renames +
                        // reopens, instead of a bare fs rename
                        // that would leave title and filename
                        // diverged.
                        let title = name.strip_suffix(".templ").unwrap_or(&name).to_owned();
                        if let Some(page_id) = self.page_id.clone() {
                            self.apply_page_rename_everywhere(&page_id, &title);
                        } else {
                            self.rename_open_file(&path, &new_path);
                        }
                        let now_path = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
                        if now_path.as_deref() == Some(new_path.as_path()) {
                            self.remap_expanded_prefix(&path, &new_path);
                        }
                    } else if new_path != path {
                        match std::fs::rename(&path, &new_path) {
                            Ok(()) => self.remap_expanded_prefix(&path, &new_path),
                            Err(e) => {
                                eprintln!("Failed to rename file {}: {e}", path.display())
                            }
                        }
                    }
                }
            }
            TreeKind::Page { file, page_id }
            | TreeKind::DatabasePage { file, page_id }
            | TreeKind::RowPage { file, page_id } => {
                let is_current_file = self
                    .storage
                    .as_ref()
                    .is_some_and(|s| s.db_path() == file.as_path());
                if is_current_file {
                    // Same propagation as the in-page title edit:
                    // index refresh + .templ file rename included.
                    self.apply_page_rename_everywhere(&page_id, &name);
                } else if let Ok(mut ws) = Workspace::open(&file)
                    && let Err(e) = ws.rename_page(&page_id, &name)
                {
                    eprintln!("Failed to rename page {page_id}: {e}");
                } else if let Some(index) = &mut self.index
                    && let Err(e) = index.refresh_file(&file)
                {
                    // Reflect the new name in the explorer now,
                    // not on the background indexer's next pass.
                    eprintln!("refresh_file failed: {e}");
                }
            }
        }
        self.rebuild_library_tree();
    }

    pub(crate) fn search_global_library(
        &self,
        query: &str,
        filter: Option<GlobalHitKind>,
    ) -> Vec<GlobalHit> {
        let live_pages = self
            .storage
            .as_ref()
            .and_then(|s| s.list_pages().ok())
            .map(|pages| {
                pages
                    .into_iter()
                    .filter(|p| !p.archived)
                    .collect::<Vec<_>>()
            });
        let live_db_path = self
            .storage
            .as_ref()
            .map(|s| s.db_path().to_string_lossy().into_owned());

        // Instant open for empty queries directly from live workspace.db.
        if query.is_empty()
            && let (Some(pages), Some(db_path)) = (&live_pages, &live_db_path)
            && filter.is_none_or(|f| f == GlobalHitKind::Page)
        {
            return pages
                .iter()
                .take(50)
                .map(|p| GlobalHit {
                    kind: GlobalHitKind::Page,
                    title: if p.title.trim().is_empty() {
                        "Untitled".to_owned()
                    } else {
                        p.title.clone()
                    },
                    context: String::new(),
                    snippet: String::new(),
                    file_path: db_path.clone(),
                    page_id: p.id.clone(),
                    block_id: String::new(),
                    favorite: p.favorite,
                    match_start: 0,
                    match_end: 0,
                })
                .collect();
        }

        if let Some(index) = &self.index
            && let Ok(hits) = index.search_global(query, 30)
        {
            let live_ids: Option<HashSet<&str>> = live_pages
                .as_ref()
                .map(|pages| pages.iter().map(|p| p.id.as_str()).collect());
            return hits
                .into_iter()
                .filter(|h| filter.is_none_or(|f| f == h.kind))
                .filter(|h| {
                    if let (Some(db_path), Some(ids)) = (&live_db_path, &live_ids)
                        && h.file_path == *db_path
                        && matches!(h.kind, GlobalHitKind::Page | GlobalHitKind::Block)
                    {
                        return ids.contains(h.page_id.as_str());
                    }
                    true
                })
                .collect();
        }
        // Fallback without an index: title search over the open file.
        match &self.storage {
            Some(storage) => match storage.list_pages() {
                Ok(pages) => pages
                    .into_iter()
                    .filter(|p| {
                        query.is_empty() || p.title.to_lowercase().contains(&query.to_lowercase())
                    })
                    .take(50)
                    .filter(|_| filter.is_none_or(|f| f == GlobalHitKind::Page))
                    .map(|p| GlobalHit {
                        kind: GlobalHitKind::Page,
                        title: p.title,
                        context: String::new(),
                        snippet: String::new(),
                        file_path: storage.db_path().to_string_lossy().into_owned(),
                        page_id: p.id,
                        block_id: String::new(),
                        favorite: p.favorite,
                        match_start: 0,
                        match_end: 0,
                    })
                    .collect(),
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        }
    }
}

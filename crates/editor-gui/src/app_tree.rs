//! Library tree: building the sidebar model, node activation,
//! creation/deletion/rename, and library search.
use super::*;

impl App {
    pub(crate) fn rebuild_library_tree(&mut self) {
        let before_nodes = self.tree_nodes.clone();
        self.tree_nodes.clear();
        let Some(dir) = self.library_dir.clone() else {
            self.sidebar_version += 1;
            return;
        };
        let indexed_pages = self
            .index
            .as_ref()
            .and_then(|index| index.list_pages().ok())
            .unwrap_or_default();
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
            file: &Path,
            depth: usize,
            expanded: &HashSet<String>,
            db_page_ids: &HashSet<String>,
            nodes: &mut Vec<TreeNode>,
            visited: &mut HashSet<String>,
        ) {
            let by_id: HashMap<&str, &templnote_storage::IndexedPage> =
                pages.iter().map(|p| (p.page_id.as_str(), p)).collect();
            fn push_page(
                page: &templnote_storage::IndexedPage,
                depth: usize,
                pages: &[templnote_storage::IndexedPage],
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
                let has_children = pages
                    .iter()
                    .any(|p| p.parent_id.as_deref() == Some(page.page_id.as_str()));
                nodes.push(TreeNode {
                    node_id: node_id.clone(),
                    label: title.to_owned(),
                    depth,
                    kind,
                    icon: Some(icon),
                    chevron_down: has_children.then_some(expanded.contains(&node_id)),
                    expandable: has_children,
                });
                if expanded.contains(&node_id) {
                    let mut children: Vec<&templnote_storage::IndexedPage> = pages
                        .iter()
                        .filter(|p| p.parent_id.as_deref() == Some(page.page_id.as_str()))
                        .collect();
                    children.sort_by_key(|p| p.title.to_lowercase());
                    for child in children {
                        push_page(
                            child,
                            depth + 1,
                            pages,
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
            roots.sort_by_key(|p| p.title.to_lowercase());
            for root in roots {
                push_page(root, depth, pages, expanded, db_page_ids, nodes, visited);
            }
            let _ = file;
        }

        fn walk_fs(
            current: &Path,
            depth: usize,
            expanded: &HashSet<String>,
            pages_by_file: &HashMap<String, Vec<templnote_storage::IndexedPage>>,
            db_page_ids: &HashSet<String>,
            nodes: &mut Vec<TreeNode>,
        ) {
            let Ok(read_dir) = std::fs::read_dir(current) else {
                return;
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
            for path in entries {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    if name == "attachments" {
                        continue;
                    }
                    let node_id = format!("dir:{}", path.display());
                    let is_open = expanded.contains(&node_id);
                    let has_visible = std::fs::read_dir(&path).is_ok_and(|mut rd| {
                        rd.any(|entry| {
                            let entry_path = entry.map(|e| e.path()).unwrap_or_default();
                            let entry_name = entry_path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            !entry_name.starts_with('.')
                                && (entry_path.is_dir() && entry_name != "attachments"
                                    || entry_path.extension().is_some_and(|ext| ext == "templ"))
                        })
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
                            &path,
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

        walk_fs(
            &dir,
            0,
            &self.expanded_nodes.clone(),
            &pages_by_file,
            &db_page_ids,
            &mut self.tree_nodes,
        );
        if self
            .selected_node
            .as_ref()
            .is_none_or(|sel| !self.tree_nodes.iter().any(|n| &n.node_id == sel))
        {
            self.selected_node = self.tree_nodes.first().map(|n| n.node_id.clone());
        }
        self.ensure_selected_visible();
        self.register_tree_diff(&before_nodes);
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
        for (idx, node) in self.tree_nodes.iter().enumerate() {
            if !before_ids.contains(node.node_id.as_str()) {
                let anchor = (0..idx)
                    .rev()
                    .find(|&j| before_ids.contains(self.tree_nodes[j].node_id.as_str()))
                    .unwrap_or(0);
                let from_offset = (anchor as f32 - idx as f32) * SIDEBAR_ROW_H;
                self.row_anims.insert(
                    node.node_id.clone(),
                    RowAnim {
                        at: Instant::now() + Duration::from_millis(stagger * 25),
                        alpha: Spring::new(0.0, 1.0, 300.0, 30.0),
                        y: Spring::new(from_offset, 0.0, 260.0, 30.0),
                    },
                );
                stagger += 1;
                self.departing_rows
                    .retain(|dep| dep.node_id != node.node_id);
            } else if let Some(&old_idx) = before_index.get(node.node_id.as_str())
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
        for (old_idx, node) in before.iter().enumerate() {
            if !after_ids.contains(node.node_id.as_str()) {
                let (pred_old, pred_new) = (0..old_idx)
                    .rev()
                    .find_map(|j| {
                        let id = before[j].node_id.as_str();
                        self.tree_nodes
                            .iter()
                            .position(|n| n.node_id == id)
                            .map(|ni| (j, ni))
                    })
                    .unwrap_or((0, 0));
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
            let block_idx: usize = self
                .selected_node
                .as_ref()?
                .strip_prefix("outline:")?
                .parse()
                .ok()?;
            self.heading_block_indices()
                .iter()
                .position(|&b| b == block_idx)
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
            None => self.unassigned_items().len(),
        };
        let view_h = (self.logical_window_height() - renderer::TOOLBAR_H).max(100.0);
        ((rows as f32 * SIDEBAR_ROW_H + 8.0) - view_h).max(0.0)
    }

    /// Smoothly scrolls a panel to `target` (spring-animated;
    /// velocity-preserving retargets on repeated calls).
    pub(crate) fn set_panel_scroll_target(&mut self, side: PanelSide, target: f32) {
        let target = target.clamp(0.0, self.panel_max_scroll(side));
        let (scroll, spring) = match side {
            PanelSide::Left => (&mut self.sidebar_scroll, &mut self.sidebar_scroll_spring),
            PanelSide::Right => (&mut self.right_scroll, &mut self.right_scroll_spring),
        };
        match spring {
            Some(spring) => spring.retarget(target),
            None => *spring = Some(Spring::new(*scroll, target, 260.0, 30.0)),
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

    /// Nudges a panel's scroll target by `delta` pixels.
    pub(crate) fn queue_panel_scroll(&mut self, side: PanelSide, delta: f32) {
        let target = self.panel_scroll_target(side) + delta;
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
        // Rows live below the toolbar, starting 8px under it.
        let view_h = (self.logical_window_height() - renderer::TOOLBAR_H).max(100.0);
        let y = index as f32 * row_h + 8.0;
        let scroll = self.panel_scroll_target(side);
        let mut target = scroll;
        if y < scroll + 2.0 {
            target = (y - 2.0).max(0.0);
        } else if y + row_h > scroll + view_h {
            target = y + row_h - view_h;
        }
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
        for (i, node) in self.tree_nodes.iter().enumerate() {
            let (alpha, y_offset) = self.row_anim_values(&node.node_id);
            merged.push((
                i as f32,
                SidebarRowView {
                    node_id: node.node_id.clone(),
                    label: node.label.clone(),
                    depth: node.depth,
                    y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + 8.0,
                    selected: self.selected_node.as_ref() == Some(&node.node_id),
                    icon: node.icon,
                    chevron_down: node.chevron_down,
                    chevron_p: self.chevron_p_for(&node.node_id, node.chevron_down),
                    hovered: false,
                    hover_p: 0.0,
                    alpha,
                    y_offset,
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
                    y: dep.frac * row_h - scroll + renderer::TOOLBAR_H + 8.0,
                    selected: dep.selected,
                    icon: dep.icon,
                    chevron_down: dep.chevron_down,
                    chevron_p: self.chevron_p_for(&dep.node_id, dep.chevron_down),
                    hovered: false,
                    hover_p: 0.0,
                    alpha,
                    y_offset: dep.y.value,
                },
            ));
        }
        merged.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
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
    pub(crate) fn assign_rows(&self, side: PanelSide) -> Vec<SidebarRowView> {
        let selected = match side {
            PanelSide::Left => self.left_empty_selected,
            PanelSide::Right => self.right_empty_selected,
        };
        self.unassigned_items()
            .into_iter()
            .enumerate()
            .map(|(i, item)| SidebarRowView {
                node_id: format!("assign:{}", item.name()),
                label: item.display_name().to_owned(),
                depth: 0,
                y: renderer::TOOLBAR_H + 8.0 + i as f32 * SIDEBAR_ROW_H,
                selected: i == selected,
                icon: None,
                chevron_down: None,
                chevron_p: 0.0,
                hovered: false,
                hover_p: 0.0,
                alpha: 1.0,
                y_offset: 0.0,
            })
            .collect()
    }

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

    pub(crate) fn create_document_in(&mut self, dir: PathBuf) {
        let mut candidate = dir.join("Untitled.templ");
        let mut counter = 2u32;
        while candidate.exists() {
            candidate = dir.join(format!("Untitled-{counter}.templ"));
            counter += 1;
        }
        if self.open_storage_at(candidate.clone()) {
            self.rebuild_library_tree();
            self.selected_node = Some(format!("file:{}", candidate.display()));
            self.sidebar_version += 1;
        }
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
            self.sidebar_edit = Some(SidebarEditState {
                node_id,
                buffer: "Untitled".to_owned(),
            });
            self.sidebar_version += 1;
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
        match node.kind {
            TreeKind::Folder(path) | TreeKind::File(path) => {
                let Some(library) = self.library_dir.clone() else {
                    return;
                };
                if self
                    .storage
                    .as_ref()
                    .is_some_and(|s| s.db_path() == path.as_path())
                {
                    eprintln!("Refusing to delete the currently open file");
                    return;
                }
                let trash = library.join(".trash");
                if std::fs::create_dir_all(&trash).is_ok() {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "item".to_owned());
                    let dest = trash.join(format!("{}-{}", chrono_like_now_ms(), name));
                    let _ = std::fs::rename(&path, &dest);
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
                        let _ = storage.delete_page(&page_id);
                    }
                    if is_current_page
                        && let Some(storage) = &mut self.storage
                        && let Ok(page) = storage.ensure_default_page()
                    {
                        self.switch_to_page(&page.id.clone());
                    }
                } else if let Ok(mut ws) = Workspace::open(&file) {
                    let _ = ws.delete_page(&page_id);
                }
            }
        }
        self.rebuild_library_tree();
    }

    pub(crate) fn commit_sidebar_rename(&mut self) {
        let Some(edit) = self.sidebar_edit.take() else {
            return;
        };
        let name = edit.buffer.trim().to_owned();
        if name.is_empty() {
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
                    let _ = std::fs::rename(&path, parent.join(&name));
                }
            }
            TreeKind::File(path) => {
                if let Some(parent) = path.parent() {
                    let new_name = if name.ends_with(".templ") {
                        name.clone()
                    } else {
                        format!("{name}.templ")
                    };
                    let _ = std::fs::rename(&path, parent.join(new_name));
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
                    if let Some(storage) = &mut self.storage {
                        let _ = storage.rename_page(&page_id, &name);
                    }
                    if self.page_id.as_deref() == Some(page_id.as_str()) {
                        self.page_title = name.clone();
                        if let Some(window) = &self.window {
                            window.set_title(&format!("Mini GPU Editor — {name}"));
                        }
                    }
                } else if let Ok(mut ws) = Workspace::open(&file) {
                    let _ = ws.rename_page(&page_id, &name);
                }
            }
        }
        self.rebuild_library_tree();
    }

    pub(crate) fn search_library_pages(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        if let Some(index) = &self.index
            && let Ok(hits) = index.search(query, limit)
        {
            return hits;
        }
        match &self.storage {
            Some(storage) => match storage.list_pages() {
                Ok(pages) => pages
                    .into_iter()
                    .filter(|p| {
                        query.is_empty() || p.title.to_lowercase().contains(&query.to_lowercase())
                    })
                    .take(limit)
                    .map(|p| SearchHit {
                        file_path: storage.db_path().to_string_lossy().into_owned(),
                        page_id: p.id,
                        title: p.title,
                        snippet: String::new(),
                    })
                    .collect(),
                Err(_) => Vec::new(),
            },
            None => Vec::new(),
        }
    }
}

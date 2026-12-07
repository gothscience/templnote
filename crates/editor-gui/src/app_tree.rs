//! Library tree: building the sidebar model, node activation,
//! creation/deletion/rename, and library search.
use super::*;

impl App {
    pub(crate) fn rebuild_library_tree(&mut self) {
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
                let icon = if is_db { "▦" } else { "•" };
                let has_children = pages
                    .iter()
                    .any(|p| p.parent_id.as_deref() == Some(page.page_id.as_str()));
                let label = if has_children {
                    let arrow = if expanded.contains(&node_id) {
                        "▾"
                    } else {
                        "▸"
                    };
                    format!("{arrow} {icon} {title}")
                } else {
                    format!("{icon} {title}")
                };
                nodes.push(TreeNode {
                    node_id: node_id.clone(),
                    label,
                    depth,
                    kind,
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
                        label: if has_visible {
                            format!("{} {name}", if is_open { "▾" } else { "▸" })
                        } else {
                            name.clone()
                        },
                        depth,
                        kind: TreeKind::Folder(path.clone()),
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
                        label: if has_children {
                            format!("{} {}", if is_open { "▾" } else { "▸" }, stem)
                        } else {
                            stem
                        },
                        depth,
                        kind: TreeKind::File(path.clone()),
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
        self.sidebar_version += 1;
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

    pub(crate) fn ensure_selected_visible_for(&mut self, side: PanelSide) {
        let Some(index) = self.selected_row_position(side) else {
            return;
        };
        let row_h = SIDEBAR_ROW_H;
        // Rows live below the toolbar, starting 8px under it.
        let view_h = (self.logical_window_height() - renderer::TOOLBAR_H).max(100.0);
        let y = index as f32 * row_h + 8.0;
        let scroll = match side {
            PanelSide::Left => &mut self.sidebar_scroll,
            PanelSide::Right => &mut self.right_scroll,
        };
        if y < *scroll + 2.0 {
            *scroll = (y - 2.0).max(0.0);
        } else if y + row_h > *scroll + view_h {
            *scroll = y + row_h - view_h;
        }
        if *scroll < 0.0 {
            *scroll = 0.0;
        }
    }

    pub(crate) fn selected_index(&self) -> Option<usize> {
        let selected = self.selected_node.as_ref()?;
        self.tree_nodes.iter().position(|n| &n.node_id == selected)
    }

    pub(crate) fn visible_tree_rows(&self, scroll: f32) -> Vec<SidebarRowView> {
        let row_h = SIDEBAR_ROW_H;
        let start = (scroll / row_h).floor().max(0.0) as usize;
        self.tree_nodes
            .iter()
            .enumerate()
            .skip(start)
            .take(80)
            .map(|(i, node)| SidebarRowView {
                node_id: node.node_id.clone(),
                label: node.label.clone(),
                depth: node.depth,
                y: i as f32 * row_h - scroll + renderer::TOOLBAR_H + 8.0,
                selected: self.selected_node.as_ref() == Some(&node.node_id),
            })
            .collect()
    }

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
            })
            .collect()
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
                    if !self.expanded_nodes.insert(node_id.to_owned()) {
                        self.expanded_nodes.remove(node_id);
                    }
                    self.rebuild_library_tree();
                }
            }
            TreeKind::File(path) => {
                if node.expandable && !self.expanded_nodes.insert(node_id.to_owned()) {
                    self.expanded_nodes.remove(node_id);
                    self.rebuild_library_tree();
                    return;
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

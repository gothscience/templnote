//! Page/storage lifecycle: opening files and pages, autosave
//! diffing, the filesystem watcher, history, clipboard, and
//! window-size persistence.
use super::*;

impl App {
    pub(crate) fn save_all_open_panes(&mut self) -> bool {
        self.sync_storage(true);
        let snapshots: Vec<_> = self
            .panes
            .inactive
            .values()
            .filter(|pane| pane.doc.revision() != pane.saved_doc_revision)
            .map(|pane| (pane.file.clone(), pane.page_id.clone(), pane.doc.clone()))
            .collect();
        let mut all_saved = true;
        for (path, page_id, doc) in snapshots {
            let (Some(path), Some(page_id)) = (path, page_id) else {
                all_saved = false;
                continue;
            };
            let Ok(mut workspace) = Workspace::open(&path) else {
                all_saved = false;
                continue;
            };
            let Ok(Some(revision)) = workspace.page_revision(&page_id) else {
                all_saved = false;
                continue;
            };
            let Ok(old_blocks) = workspace.get_blocks(&page_id) else {
                all_saved = false;
                continue;
            };
            let deleted: Vec<&str> = old_blocks.iter().map(|block| block.id.as_str()).collect();
            let entries = Self::flat_save_entries(&doc);
            let upserts: Vec<BlockUpsert> = entries
                .iter()
                .map(|(block, parent, column, pos)| {
                    let mut dto = block_to_dto(block);
                    dto.parent_id = parent.clone();
                    dto.column = *column;
                    BlockUpsert {
                        block: dto,
                        pos: *pos as f64 * 1024.0,
                    }
                })
                .collect();
            if workspace
                .apply_block_changes(&page_id, &upserts, &deleted, Some(revision))
                .is_err()
            {
                all_saved = false;
            }
        }
        if all_saved {
            for pane in self.panes.inactive.values_mut() {
                pane.saved_doc_revision = pane.doc.revision();
            }
        }
        all_saved && !self.has_unsaved_page_changes()
    }

    pub(crate) fn has_unsaved_page_changes(&self) -> bool {
        self.doc.revision() != self.saved_doc_revision
            || self
                .panes
                .inactive
                .values()
                .any(|pane| pane.doc.revision() != pane.saved_doc_revision)
            || self.title_persist_deadline.is_some()
            || self.title_file_dirty
            || self.cover_persist_deadline.is_some()
    }

    pub(crate) fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub(crate) fn copy_selection(&mut self) {
        // Multi-block selection: Markdown to the OS clipboard,
        // whole blocks to the rich internal clipboard (paste
        // inside the app restores kinds/spans/tables verbatim).
        if self.doc.has_block_selection() {
            let text = self.doc.selected_blocks_markdown();
            self.block_clipboard = Some(self.doc.selected_block_clones());
            self.internal_clipboard = text.clone();
            if let Some(clipboard) = &mut self.clipboard
                && let Err(e) = clipboard.set_text(text)
            {
                eprintln!("Failed to copy to the OS clipboard: {e}");
            }
            return;
        }
        if !self.doc.has_selection() {
            return;
        }
        self.block_clipboard = None;
        let text = self.doc.selected_text();
        self.internal_clipboard = text.clone();
        if let Some(clipboard) = &mut self.clipboard
            && let Err(e) = clipboard.set_text(text)
        {
            eprintln!("Failed to copy to the OS clipboard: {e}");
        }
    }

    pub(crate) fn cut_selection(&mut self) {
        if self.doc.has_block_selection() {
            self.copy_selection();
            if self.doc.delete_selected_blocks() {
                self.refresh_media_cache();
            }
            return;
        }
        self.copy_selection();
        self.doc.delete_selection();
    }

    /// Current clipboard text (OS clipboard, falling back to the
    /// internal copy on any error).
    pub(crate) fn clipboard_text(&mut self) -> String {
        match &mut self.clipboard {
            Some(clipboard) => match clipboard.get_text() {
                Ok(text) => text,
                Err(e) => {
                    eprintln!("Failed to read the OS clipboard ({e}); using internal copy");
                    self.internal_clipboard.clone()
                }
            },
            None => self.internal_clipboard.clone(),
        }
    }

    /// Sets both the internal copy and (best-effort) the OS
    /// clipboard. Used by modal-field copy/cut.
    pub(crate) fn set_clipboard_text(&mut self, text: &str) {
        self.block_clipboard = None;
        self.internal_clipboard = text.to_owned();
        if let Some(clipboard) = &mut self.clipboard
            && let Err(e) = clipboard.set_text(text.to_owned())
        {
            eprintln!("Failed to write the OS clipboard ({e}); kept internal copy");
        }
    }

    pub(crate) fn paste(&mut self) {
        // Rich internal blocks win over the OS text when they
        // are the most recent copy (any plain-text copy clears
        // them): pasting restores the copied blocks verbatim
        // after the caret block instead of re-parsing Markdown.
        if let Some(blocks) = self.block_clipboard.clone()
            && !blocks.is_empty()
        {
            let path = self.doc.cursor();
            if self.doc.insert_blocks_after(&path, blocks) {
                self.block_select_anchor = None;
                self.after_text_insert();
                return;
            }
        }
        let text = self.clipboard_text();
        if !text.is_empty() {
            self.doc.insert_text(&text);
            self.after_text_insert();
        }
    }

    /// Watches the workspace database files; on change, wakes the event
    /// loop so the next redraw reloads the page immediately. Events are
    /// debounced (150 ms) because a single SQLite commit touches the WAL
    /// several times.
    pub(crate) fn start_storage_watcher(&mut self, db_path: &Path) {
        let Some(proxy) = self.event_proxy.clone() else {
            return;
        };
        // Retire the previous watcher: flag it to stop (its
        // park-timeout loop notices within ~50ms, drops the
        // notify watcher/inotify fd, and the thread exits). The
        // JoinHandle is dropped (detached), never joined on the
        // UI thread.
        if let Some(stop) = self.watcher_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.watcher_thread = None;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.watcher_stop = Some(std::sync::Arc::clone(&stop));
        let dir = match db_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let db_name = db_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.templ".to_string());
        self.watcher_thread = Some(std::thread::spawn(move || {
            let last_send = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
            let last_send_cb = Arc::clone(&last_send);
            let proxy_cb = proxy.clone();
            let wal_name = format!("{db_name}-wal");
            let shm_name = format!("{db_name}-shm");
            use notify::Watcher as _;
            let mut watcher =
                match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                    let Ok(event) = res else { return };
                    let relevant = event.paths.iter().any(|path| {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| {
                                name == db_name.as_str()
                                    || name == wal_name.as_str()
                                    || name == shm_name.as_str()
                            })
                    });
                    if !relevant {
                        return;
                    }
                    let mut last = last_send_cb
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if last.elapsed() >= Duration::from_millis(150) {
                        *last = Instant::now();
                        drop(last);
                        let _ = proxy_cb.send_event(AppUserEvent::StorageChanged);
                    }
                }) {
                    Ok(watcher) => watcher,
                    Err(e) => {
                        eprintln!("Failed to create storage watcher: {e}");
                        return;
                    }
                };
            if let Err(e) = watcher.watch(&dir, notify::RecursiveMode::NonRecursive) {
                eprintln!("Failed to watch {}: {e}", dir.display());
                return;
            }
            // Park in bounded waits so a replaced watcher notices
            // the stop flag, drops `watcher` (closing its inotify
            // fd), and exits instead of leaking forever.
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::park_timeout(Duration::from_millis(50));
            }
        }));
    }

    /// Opens a workspace, choosing its default (or newly created)
    /// page. Callers that must not create a page use
    /// `open_storage_at_page` with an explicit `page_id`.
    pub(crate) fn open_storage_at(&mut self, db_path: PathBuf) -> bool {
        self.open_storage_at_page(db_path, None)
    }

    /// Opens a specific page in a workspace. `None` selects the
    /// default page, creating an "Untitled" one when the file is
    /// empty (only for explicit user-initiated document creation).
    pub(crate) fn open_storage_at_page(&mut self, db_path: PathBuf, page_id: Option<&str>) -> bool {
        // Flush a pending cover-title edit against the OLD
        // file/storage before the swap below — afterwards the
        // commit would target the wrong database (the switch
        // gate inside switch_to_page runs too late for this).
        if self.title_edit.is_some() {
            self.commit_title_edit();
        }
        if self.page_id.is_some() {
            // `page_id` is cleared before loading the destination
            // below, so the normal switch_to_page flush cannot save
            // the outgoing buffer. Flush it while its storage and
            // page are still paired.
            if !self.save_all_open_panes() {
                eprintln!("Cannot switch documents while the current document has unsaved changes");
                return false;
            }
        }
        self.pending_history_prev = self.current_entry();
        // Save the outgoing page's view under the *old* file before the
        // storage swap (the inner switch_to_page must not re-save it
        // under the new file, hence clearing page_id).
        self.remember_page_view();
        match Workspace::open(&db_path) {
            Ok(mut ws) => {
                let opened_path = ws.db_path().to_path_buf();
                let chosen = if let Some(id) = page_id {
                    let exists = ws
                        .list_pages()
                        .ok()
                        .is_some_and(|pages| pages.iter().any(|page| page.id == id));
                    if exists {
                        Some(id.to_owned())
                    } else {
                        crate::app_home::preferred_existing_page(&ws)
                    }
                } else {
                    match ws.ensure_default_page() {
                        Ok(page) => Some(page.id),
                        Err(e) => {
                            eprintln!("Failed to open default page: {e}");
                            return false;
                        }
                    }
                };
                let Some(chosen) = chosen else {
                    eprintln!("No page is available in {}", db_path.display());
                    return false;
                };
                crate::media_cache::migrate_legacy_cache_for_workspace(&opened_path);
                // Keep the current document active if opening the
                // destination fails; only clear its page after the
                // new workspace has been opened successfully.
                self.page_id = None;
                let old_storage = self.storage.replace(ws);
                let old_page_id = self.page_id.take();
                let switched = self.switch_to_page(&chosen);
                if !switched {
                    self.storage = old_storage;
                    self.page_id = old_page_id;
                    return false;
                }
                if self.watched_db_path.as_deref() != Some(opened_path.as_path()) {
                    self.watched_db_path = Some(opened_path.clone());
                    self.start_storage_watcher(&opened_path);
                }
                true
            }
            Err(e) => {
                eprintln!("Failed to open workspace at {}: {e}", db_path.display());
                false
            }
        }
    }

    pub(crate) fn apply_link_from_clipboard(&mut self) {
        let text = match &mut self.clipboard {
            Some(clipboard) => clipboard
                .get_text()
                .unwrap_or_else(|_| self.internal_clipboard.clone()),
            None => self.internal_clipboard.clone(),
        };
        let url = text.trim();
        if url.contains("://") || url.starts_with("www.") {
            self.doc.set_link_on_selection(url.to_owned());
        } else {
            eprintln!("Ctrl+K: clipboard does not contain a URL");
        }
    }

    /// Ctrl+Enter: the primary action for the current block — toggle a
    /// todo, play/pause media, open a file block, or (otherwise) Enter.
    pub(crate) fn new_page(&mut self) {
        let created = match &mut self.storage {
            Some(storage) => storage.create_page("Untitled"),
            None => return,
        };
        match created {
            Ok(page) => {
                self.switch_to_page(&page.id);
            }
            Err(e) => eprintln!("Failed to create page: {e}"),
        }
    }

    pub(crate) fn cycle_page(&mut self, forward: bool) {
        let pages = match &self.storage {
            Some(storage) => match storage.list_pages() {
                Ok(pages) => pages,
                Err(e) => {
                    eprintln!("Failed to list pages: {e}");
                    return;
                }
            },
            None => return,
        };
        if pages.len() < 2 {
            return;
        }
        let current = pages
            .iter()
            .position(|page| self.page_id.as_ref().is_some_and(|id| id == &page.id));
        let next = match current {
            Some(i) if forward => (i + 1) % pages.len(),
            Some(i) => (i + pages.len() - 1) % pages.len(),
            None => 0,
        };
        let next_id = pages[next].id.clone();
        self.switch_to_page(&next_id);
    }

    /// Flattened (block, parent container id, column, pos-in-list)
    /// entries in reading order — the unit of incremental saves.
    /// Column children save incrementally just like top-level
    /// blocks (previously any document containing columns took a
    /// full rewrite of every block on each autosave).
    pub(crate) fn flat_save_entries(doc: &Document) -> Vec<(&Block, Option<String>, u32, usize)> {
        let mut out = Vec::new();
        for (pos, block) in doc.blocks().iter().enumerate() {
            out.push((block, None, 0, pos));
            if block.kind == BlockKind::Columns
                && let Some(cols) = &block.columns
            {
                for (ci, col) in cols.iter().enumerate() {
                    for (j, child) in col.blocks().iter().enumerate() {
                        out.push((child, Some(block.id.clone()), ci as u32, j));
                    }
                }
            }
        }
        out
    }

    fn flat_fingerprint(block: &Block, pos: usize, parent: &Option<String>, column: u32) -> u64 {
        use std::hash::Hash;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        block_fingerprint(block, pos).hash(&mut hasher);
        parent.hash(&mut hasher);
        column.hash(&mut hasher);
        hasher.finish()
    }

    /// Rebaselines the incremental-save state from the current doc.
    pub(crate) fn reset_saved_blocks(&mut self) {
        let entries = Self::flat_save_entries(&self.doc);
        self.last_saved_order = entries.iter().map(|(b, _, _, _)| b.id.clone()).collect();
        self.last_saved_blocks = entries
            .into_iter()
            .map(|(block, parent, column, pos)| {
                let mut dto = block_to_dto(block);
                dto.parent_id = parent.clone();
                dto.column = column;
                (
                    block.id.clone(),
                    (Self::flat_fingerprint(block, pos, &parent, column), dto),
                )
            })
            .collect();
    }

    /// Computes upserts/deletions against the last-saved state without
    /// cloning unchanged blocks into DTOs. Returns the new saved state
    /// (to install only after a successful write).
    pub(crate) fn compute_incremental_save(
        &mut self,
    ) -> (Vec<BlockUpsert>, Vec<String>, SavedBlocks, Vec<String>) {
        let mut old_map = std::mem::take(&mut self.last_saved_blocks);
        let mut new_map: SavedBlocks = HashMap::new();
        let entries = Self::flat_save_entries(&self.doc);
        let mut order = Vec::with_capacity(entries.len());
        let mut upserts = Vec::new();
        for (block, parent, column, pos) in &entries {
            order.push(block.id.clone());
            let fp = Self::flat_fingerprint(block, *pos, parent, *column);
            let unchanged = matches!(old_map.get(&block.id), Some((old_fp, _)) if *old_fp == fp);
            if unchanged {
                let (_, dto) = old_map.remove(&block.id).expect("checked above");
                new_map.insert(block.id.clone(), (fp, dto));
            } else {
                let mut dto = block_to_dto(block);
                dto.parent_id = parent.clone();
                dto.column = *column;
                upserts.push(BlockUpsert {
                    block: dto.clone(),
                    pos: *pos as f64 * 1024.0,
                });
                new_map.insert(block.id.clone(), (fp, dto));
            }
        }
        let deleted: Vec<String> = self
            .last_saved_order
            .iter()
            .filter(|id| !new_map.contains_key(id.as_str()))
            .cloned()
            .collect();
        (upserts, deleted, new_map, order)
    }

    /// Begins a GPU crossfade blend from the currently rendered scene
    /// to the next frame (used for all page and standalone view switches).
    pub(crate) fn begin_view_transition(&mut self) {
        if let Some(renderer) = &mut self.renderer {
            renderer.begin_scene_transition();
            self.fade_anim = Some(Spring::new(0.0, 1.0, 200.0, 26.0));
        }
    }

    pub(crate) fn switch_to_page(&mut self, page_id: &str) -> bool {
        // Flush any pending debounced autosave first: switching
        // inside the 300ms debounce window must not lose edits.
        self.save_pending_blocks(true, Instant::now());
        // Flush any debounced cover persist for the outgoing page
        // before its meta reloads.
        self.flush_cover_persist();
        // Title-edit gate: switching away commits a non-blank
        // rename (blank = cancel) instead of silently dropping
        // the edit when the header state resets below.
        if self.title_edit.is_some() && self.page_id.as_deref() != Some(page_id) {
            self.commit_title_edit();
        }
        self.remember_page_view();
        let entry_prev = self.current_entry();
        let loaded = match &self.storage {
            Some(storage) => storage.load_document(page_id),
            None => return false,
        };
        match loaded {
            Ok(Some((title, doc, revision))) => {
                self.begin_view_transition();
                self.doc = doc;
                let mut pre_upgrade: Option<Document> = None;
                // Keep internal `page:<id>` link labels synchronized with
                // the target pages' current titles in workspace.db.
                if let Some(storage) = &self.storage {
                    let ids = self.doc.linked_page_ids();
                    if !ids.is_empty()
                        && let Ok(titles) = storage.resolve_page_titles(&ids)
                    {
                        self.doc.sync_page_link_labels(&titles);
                    }
                    // Turn database link labels into non-editable button
                    // blocks, and refresh existing buttons' titles.
                    if let Ok(dbs) = storage.list_databases() {
                        let db_by_page: HashMap<String, (String, String)> = dbs
                            .iter()
                            .map(|d| (d.page_id.clone(), (d.id.clone(), d.title.clone())))
                            .collect();
                        let title_by_db: HashMap<String, String> =
                            dbs.into_iter().map(|d| (d.id, d.title)).collect();
                        let before = self.doc.clone();
                        if self
                            .doc
                            .upgrade_database_buttons(&db_by_page, &title_by_db)
                        {
                            pre_upgrade = Some(before);
                        }
                    }
                    self.refresh_database_page_ids();
                }
                self.doc_vim.reset_transient();
                self.doc_vim.set_mode(vim::VimMode::Normal);
                self.vim_visual = None;
                self.page_id = Some(page_id.to_owned());
                self.home_open = false;
                self.settings_open = false;
                self.settings_alpha_spring = None;
                self.settings_y_spring = None;
                self.font_dropdown = None;
                if let Some((left, right)) = self.saved_panels.take() {
                    self.left_panel.open = left;
                    self.right_panel.open = right;
                }
                self.track_active_buffer();
                // Opening from the file explorer or switching tabs
                // must return typing to the document, not leave Vim
                // keys captured by the previously focused sidebar.
                self.panel_focus = PanelFocus::Editor;
                self.page_title = title.clone();
                self.page_revision = revision;
                if let Some(before) = pre_upgrade {
                    // Persist the one-time upgrade from database link
                    // paragraphs to button blocks so the index sees it.
                    let after = self.doc.clone();
                    self.doc = before;
                    self.reset_saved_blocks();
                    self.doc = after;
                    self.saved_doc_revision = revision;
                    self.last_seen_doc_revision = revision;
                    self.save_pending_blocks(true, Instant::now());
                } else {
                    self.saved_doc_revision = self.doc.revision();
                    self.last_seen_doc_revision = self.doc.revision();
                    self.reset_saved_blocks();
                }
                self.save_deadline = None;
                self.desired_column = None;
                // Restore this page's saved caret/scroll, if any.
                let view_key = self
                    .storage
                    .as_ref()
                    .map(|st| (st.db_path().to_path_buf(), page_id.to_owned()));
                if let Some(key) = view_key
                    && let Some((saved_cursor, saved_scroll)) = self.page_views.get(&key).copied()
                {
                    self.doc.place_cursor(saved_cursor, false);
                    self.caret_after = false;
                    if let Some(renderer) = &mut self.renderer {
                        renderer.set_scroll(saved_scroll.max(0.0));
                    }
                }
                self.videos.clear();
                self.video_deadline = None;
                self.audio_player = None;
                self.audio_playing = None;
                self.database_focused = false;
                // Header state resets per page; refresh_inspector
                // reloads cover meta and snaps the band animation.
                self.title_edit = None;
                // Transient editors/popups belong to the old page:
                // cancel them outright (never commit into the new
                // document, never leave a stale buffer behind).
                self.table_edit = None;
                self.table_focus = None;
                self.meta_edit = None;
                self.sidebar_edit = None;
                self.link_popup = None;
                self.slash_menu = None;
                self.block_menu = None;
                self.link_preview = None;
                self.switcher = None;
                self.emoji_picker = None;
                self.heading_cache.borrow_mut().take();
                self.cover_drag = None;
                self.cover_anim = Spring::sel(0.0);
                // In-flight drags/resizes belong to the old page:
                // drop every one so their motion handlers cannot
                // mutate the new document.
                self.column_resize = None;
                self.gutter_drag = None;
                self.drag_float = None;
                self.drag_float_x = None;
                self.dragging = false;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_drag_preview(None);
                    renderer.set_drag_x_offset(0.0);
                    renderer.set_drag_gutter(None);
                    renderer.set_resizing(false);
                    renderer.set_resize_at_limit(false);
                    renderer.end_drag_capture();
                }
                self.refresh_database_state();
                self.refresh_inspector();
                if let Some(window) = &self.window {
                    window.set_title(&format!("templnote — {title}"));
                }
                self.refresh_media_cache();
                // Start the GPU scene blend and cancel any smooth scroll.
                self.scroll_spring = None;
                self.doc_glide.clear();
                self.prev_doc_sel = None;
                self.sel_fade_start = None;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_caret_offset((0.0, 0.0));
                }
                let prev = self.pending_history_prev.take().or(entry_prev);
                if self.suppress_history {
                    self.suppress_history = false;
                } else if let Some(prev) = prev
                    && (prev.page_id != page_id
                        || self
                            .storage
                            .as_ref()
                            .is_some_and(|s| s.db_path() != prev.file.as_path()))
                {
                    self.history_back.push(prev);
                    if self.history_back.len() > 512 {
                        self.history_back.remove(0);
                    }
                    self.history_forward.clear();
                }
                self.toolbar_version += 1;
                true
            }
            Ok(None) => false,
            Err(e) => {
                eprintln!("Failed to load page from storage: {e}");
                false
            }
        }
    }

    pub(crate) fn start_indexer(&self, dir: PathBuf) {
        let Some(proxy) = self.event_proxy.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let Ok(mut index) = LibraryIndex::open(&dir) else {
                return;
            };
            if index.reindex_all(&dir).is_err() {
                return;
            }
            let _ = proxy.send_event(AppUserEvent::StorageChanged);
            let (tx, rx) = std::sync::mpsc::channel::<PathBuf>();
            use notify::Watcher as _;
            let mut watcher =
                match notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                    if let Ok(event) = res {
                        for path in event.paths {
                            if path.extension().is_some_and(|ext| ext == "templ") {
                                let _ = tx.send(path);
                            }
                        }
                    }
                }) {
                    Ok(watcher) => watcher,
                    Err(_) => return,
                };
            if watcher
                .watch(&dir, notify::RecursiveMode::Recursive)
                .is_err()
            {
                return;
            }
            loop {
                let first = match rx.recv() {
                    Ok(path) => path,
                    Err(_) => return,
                };
                let mut pending: HashSet<PathBuf> = HashSet::from([first]);
                std::thread::sleep(Duration::from_millis(300));
                while let Ok(path) = rx.try_recv() {
                    pending.insert(path);
                }
                for path in pending {
                    let result = index.reindex_file(&path);
                    if let Err(e) = result {
                        eprintln!("reindex_file failed: {e}");
                    }
                }
                let _ = proxy.send_event(AppUserEvent::StorageChanged);
            }
        });
    }

    pub(crate) fn flush_window_size(&mut self) {
        self.size_save_deadline = None;
        let mut dirty = self.settings_dirty;
        if let Some((width, height)) = self.pending_window_size.take()
            && (width, height) != self.last_saved_size
        {
            self.last_saved_size = (width, height);
            dirty = true;
        }
        if dirty {
            self.settings_dirty = false;
            save_settings(&PersistedSettings {
                size: self.last_saved_size,
                left: self.left_panel.clone(),
                right: self.right_panel.clone(),
                zoom: self.zoom,
                editor_font: self.editor_font.clone(),
                ui_font: self.ui_font.clone(),
                code_font: self.code_font.clone(),
                editor_font_size: self.editor_font_size,
                snow_theme: self.snow_theme,
                background: self.background.clone(),
                backdrop_blur: self.backdrop_blur,
                debug_borders: self.debug_borders,
                ruled_lines: self.ruled_lines,
                line_numbers: self.line_numbers,
                theme_preset: self.theme_preset.clone(),
                theme_mode: self.theme_mode,
            });
        }
    }

    pub(crate) fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
        self.size_save_deadline = Some(Instant::now() + SAVE_DEBOUNCE);
    }

    /// Queues a smooth-scroll delta (settled in `update_animations`).
    /// Repeated notches only retarget the spring, preserving velocity.
    /// Queues a relative scroll delta into the scroll spring.
    /// Wheel notches and trackpad pixels both retarget the same
    /// critically-damped spring (velocity preserved across
    /// retargets, so repeated events compose into continuous
    /// motion); targets rubber-band past the ends instead of
    /// hard-clamping. Trackpad deltas additionally seed the
    /// spring's initial velocity (momentum tail on flick).
    pub(crate) fn queue_scroll(&mut self, delta: f32, momentum: bool) {
        let now = Instant::now();
        self.last_doc_scroll_input = Some(now);
        if momentum {
            if let Some(t) = self.last_scroll_queue_t {
                let dt = (now - t).as_secs_f32().max(0.001);
                let inst = (delta / dt).clamp(-4000.0, 4000.0);
                self.scroll_vel_ema += (inst - self.scroll_vel_ema) * 0.35;
            } else {
                // First event of a gesture has no Δt yet; seed
                // from the delta at a nominal touchpad rate so
                // the flick direction/speed registers at once.
                self.scroll_vel_ema = (delta * 90.0).clamp(-3500.0, 3500.0);
            }
            self.last_scroll_queue_t = Some(now);
        } else {
            self.scroll_vel_ema = 0.0;
            self.last_scroll_queue_t = None;
        }
        if let Some(renderer) = &self.renderer {
            let max = renderer.max_scroll();
            match &mut self.scroll_spring {
                Some(spring) => {
                    // New input retakes control from any bounce
                    // tuning left by an overscroll settle.
                    spring.stiffness = 260.0;
                    spring.damping = 36.0;
                    let target = renderer::rubberize_target(spring.target, delta, max);
                    spring.retarget(target);
                    if momentum {
                        // Continuous trackpad events: blend the
                        // spring velocity toward the finger
                        // velocity so lifting off leaves a real
                        // momentum tail instead of dying at the
                        // last target.
                        let kick = self.scroll_vel_ema.clamp(-3500.0, 3500.0);
                        spring.velocity = spring.velocity * 0.55 + kick * 0.45;
                    }
                }
                None => {
                    let start = renderer.scroll_offset();
                    let target = renderer::rubberize_target(start, delta, max);
                    // ζ = 36 / (2√260) ≈ 1.12: overdamped, the
                    // approach never overshoots its target — the
                    // old 30 (ζ≈0.93) micro-bounced at every settle.
                    let mut spring = Spring::new(start, target, 260.0, 36.0);
                    if momentum {
                        spring.velocity = self.scroll_vel_ema.clamp(-3500.0, 3500.0);
                    }
                    self.scroll_spring = Some(spring);
                }
            }
        }
    }

    /// Animates an absolute scroll offset (caret reveal, jump
    /// navigation): snappier tuning than the wheel spring,
    /// velocity preserved when retargeting mid-flight.
    pub(crate) fn scroll_to_animated(&mut self, target: f32) {
        let Some(renderer) = &self.renderer else {
            return;
        };
        let target = target.clamp(0.0, renderer.max_scroll());
        match &mut self.scroll_spring {
            Some(spring) => {
                spring.stiffness = 350.0;
                spring.damping = 37.0;
                spring.retarget(target)
            }
            None => {
                let start = renderer.scroll_offset();
                if (target - start).abs() > 0.01 {
                    self.scroll_spring = Some(Spring::new(start, target, 350.0, 37.0));
                }
            }
        }
    }

    /// Next ladder zoom level above the current zoom.
    pub(crate) fn zoom_up(&self) -> f32 {
        ZOOM_LADDER
            .iter()
            .copied()
            .find(|step| *step > self.zoom * 1.001)
            .unwrap_or(3.0)
    }

    /// Next ladder zoom level below the current zoom.
    pub(crate) fn zoom_down(&self) -> f32 {
        ZOOM_LADDER
            .iter()
            .rev()
            .copied()
            .find(|step| *step < self.zoom * 0.999)
            .unwrap_or(0.5)
    }

    pub(crate) fn apply_zoom(&mut self, zoom: f32) {
        if let Some(renderer) = &mut self.renderer {
            renderer.set_zoom(zoom);
            self.zoom = renderer.zoom();
        } else {
            self.zoom = clamp_zoom(zoom);
        }
        self.mark_settings_dirty();
    }

    pub(crate) fn current_entry(&self) -> Option<HistoryEntry> {
        let page_id = self.page_id.clone()?;
        let file = self.storage.as_ref()?.db_path().to_path_buf();
        Some(HistoryEntry { file, page_id })
    }

    pub(crate) fn remember_page_view(&mut self) {
        let (Some(storage), Some(page_id)) = (&self.storage, &self.page_id) else {
            return;
        };
        let key = (storage.db_path().to_path_buf(), page_id.clone());
        let scroll = self.renderer.as_ref().map_or(0.0, |r| r.scroll_offset());
        self.page_views
            .insert(key.clone(), (self.doc.cursor(), scroll));
        // LRU order maintenance + hard cap (512 entries).
        self.page_view_order.retain(|k| k != &key);
        self.page_view_order.push_back(key);
        while self.page_views.len() > 512
            && let Some(old) = self.page_view_order.pop_front()
        {
            self.page_views.remove(&old);
        }
    }

    pub(crate) fn navigate_entry(&mut self, entry: &HistoryEntry) {
        let current_path = self
            .storage
            .as_ref()
            .map(|storage| storage.db_path().to_path_buf());
        if current_path.as_deref() != Some(entry.file.as_path()) {
            self.open_storage_at(entry.file.clone());
        }
        self.switch_to_page(&entry.page_id);
    }

    pub(crate) fn go_back(&mut self) {
        let Some(target) = self.history_back.pop() else {
            return;
        };
        if let Some(current) = self.current_entry() {
            self.history_forward.push(current);
            if self.history_forward.len() > 512 {
                self.history_forward.remove(0);
            }
        }
        self.suppress_history = true;
        self.navigate_entry(&target);
        self.toolbar_version += 1;
    }

    pub(crate) fn go_forward(&mut self) {
        let Some(target) = self.history_forward.pop() else {
            return;
        };
        if let Some(current) = self.current_entry() {
            self.history_back.push(current);
            if self.history_back.len() > 512 {
                self.history_back.remove(0);
            }
        }
        self.suppress_history = true;
        self.navigate_entry(&target);
        self.toolbar_version += 1;
    }

    /// Commits open modal field editors before an external
    /// reload replaces the document. Returns false when a
    /// database cell commit was refused (invalid value) and
    /// the edit is still open — callers must not reload over it.
    fn commit_modal_fields_for_reload(&mut self) -> bool {
        if self.title_edit.is_some() {
            self.commit_title_edit();
        }
        if let Some(edit) = self.meta_edit.clone() {
            self.meta_edit = None;
            self.commit_meta_edit(edit.key.clone(), &edit.buffer);
        }
        if self.sidebar_edit.is_some() {
            self.commit_sidebar_rename();
        }
        if self.table_edit.is_some() {
            self.commit_table_edit();
        }
        if self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
        {
            self.commit_cell_edit();
        }
        !self
            .database
            .as_ref()
            .is_some_and(|db| db.editing.is_some())
    }

    pub(crate) fn reload_from_storage(&mut self) -> bool {
        let Some(page_id) = self.page_id.clone() else {
            return false;
        };
        self.switch_to_page(&page_id)
    }

    /// Autosaves after edits and picks up external (e.g. MCP) changes.
    /// Called before every frame. Local saves are debounced (300 ms after
    /// the last edit) and write only changed blocks; with `force` (on
    /// quit) the debounce is bypassed so nothing pending is lost.
    pub(crate) fn sync_storage(&mut self, force: bool) {
        // System-mode live follow: adopt portal color-scheme
        // changes published by the watcher thread (twin swap),
        // including while the home screen is showing.
        let sys_light = self
            .system_scheme_shared
            .load(std::sync::atomic::Ordering::Relaxed);
        if sys_light != self.system_light {
            self.system_light = sys_light;
            if self.theme_mode == ThemeMode::System {
                self.apply_mode_twin();
            }
        }
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        if self.storage.is_none() {
            return;
        }
        let now = Instant::now();
        if self
            .cover_persist_deadline
            .is_some_and(|deadline| force || now >= deadline)
        {
            self.flush_cover_persist();
        }
        // Page titles are saved only by an explicit write.
        if force {
            self.flush_title_autosave(true);
            // A forced sync (quit / manual save) also settles
            // the deferred .templ filename sync for titles.
            self.finish_title_file_sync();
        }
        // External-edit detection is throttled: a SQLite revision query
        // on every redraw (every keystroke/video frame) is wasteful;
        // 500ms latency on external reloads is imperceptible here.
        let check_due = force
            || self
                .last_ext_check
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(500));
        if check_due {
            self.last_ext_check = Some(now);
            let db_revision = match self.storage.as_ref().unwrap().page_revision(&page_id) {
                Ok(revision) => revision,
                Err(e) => {
                    eprintln!("Failed to check page revision: {e}");
                    None
                }
            };
            if let Some(db_revision) = db_revision
                && db_revision != self.page_revision
            {
                if self.doc.revision() != self.saved_doc_revision {
                    // Pending local edits must not be discarded by
                    // an external reload: adopt the external
                    // revision as the expected one so the debounced
                    // save below flushes the local state (an
                    // incremental save only touches blocks changed
                    // locally, preserving external edits elsewhere).
                    self.page_revision = db_revision;
                } else {
                    // Commit modal field editors first so the
                    // reload doesn't silently discard them
                    // (document cleanliness doesn't cover them);
                    // a refused db-cell commit defers the reload.
                    if self.commit_modal_fields_for_reload() {
                        eprintln!("Page changed externally (revision {db_revision}); reloading");
                        self.reload_from_storage();
                    }
                }
            }
        }
        if force {
            self.save_pending_blocks(true, now);
        }
    }

    /// The debounced-save tail of `sync_storage`, split out so
    /// page switches can flush pending edits (with `force`)
    /// without the external-reload branch recursing through
    /// `reload_from_storage`.
    pub(crate) fn save_pending_blocks(&mut self, _force: bool, _now: Instant) {
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        if self.doc.revision() == self.saved_doc_revision {
            self.save_deadline = None;
            return;
        }
        let (upserts, deleted, new_saved, new_order) = self.compute_incremental_save();
        if upserts.is_empty() && deleted.is_empty() {
            self.saved_doc_revision = self.doc.revision();
            self.last_saved_blocks = new_saved;
            self.last_saved_order = new_order;
            self.save_deadline = None;
            return;
        }
        let deleted_refs: Vec<&str> = deleted.iter().map(String::as_str).collect();
        let result = {
            let storage = self.storage.as_mut().unwrap();
            storage.apply_block_changes(&page_id, &upserts, &deleted_refs, Some(self.page_revision))
        };
        match result {
            Ok(new_revision) => {
                self.page_revision = new_revision;
                self.saved_doc_revision = self.doc.revision();
                self.last_saved_blocks = new_saved;
                self.last_saved_order = new_order;
                self.save_deadline = None;
                // The page title is independent metadata (header /
                // sidebar renames, daily-note dates): saving content
                // never renames the page from the first block.
                // Link targets may have changed with this save:
                // refresh broken-link styling/backlinks (the index
                // thread reindexes the file separately).
                self.refresh_inspector();
            }
            Err(templnote_storage::StorageError::RevisionConflict { .. }) => {
                eprintln!("Save conflict; reloading the external version");
                self.reload_from_storage();
            }
            Err(e) => eprintln!("Failed to autosave page: {e}"),
        }
    }

    /// Ctrl+Shift+D: open (creating if needed) today's daily note at
    /// `Daily/<YYYY-MM-DD>.templ` in the library, titled by date.
    /// The date is the current UTC date.
    pub(crate) fn open_daily_note(&mut self) {
        let Some(library_dir) = self.library_dir.clone() else {
            return;
        };
        let date = today_date_string();
        let daily_dir = library_dir.join("Daily");
        if std::fs::create_dir_all(&daily_dir).is_err() {
            return;
        }
        let path = daily_dir.join(format!("{date}.templ"));
        if path.symlink_metadata().is_err() {
            match templnote_storage::Workspace::open(&path) {
                Ok(mut ws) => match ws.ensure_default_page() {
                    Ok(page) => {
                        if let Err(e) = ws.rename_page(&page.id, &date) {
                            eprintln!("Failed to name daily note page: {e}");
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed to create daily note: {e}");
                        return;
                    }
                },
                Err(e) => {
                    eprintln!("Failed to create daily note file: {e}");
                    return;
                }
            }
        }
        self.open_storage_at(path);
        self.library_dirty = true;
    }
}

/// Today's date (UTC) as `YYYY-MM-DD`, for daily-note filenames/titles.
fn today_date_string() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (y, m, d, ..) = templnote_storage::civil_from_unix(secs);
    format!("{y:04}-{m:02}-{d:02}")
}

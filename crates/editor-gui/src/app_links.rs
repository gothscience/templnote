//! Typed internal links (P0-1), page properties/tags inspector
//! (P0-2), and the hover preview — the GUI logic behind the
//! `[[` completion popup, link navigation/preview, backlinks and
//! broken-link display. All popups here follow the shared
//! two-way spring lifecycle: `Spring::popup_in`/`popup_y` fade and
//! rise in on open, retarget back to 0/10px on close, and the
//! state is dropped only once the springs settle (see
//! `update_animations` in main.rs).
use super::*;
use crate::app_views::center_window_start;
use editor_core::LinkTarget;

impl App {
    // ----- `[[` completion popup -----

    pub(crate) fn close_link_popup(&mut self) {
        if let Some(state) = &mut self.link_popup {
            state.closing = true;
            state.alpha_spring.retarget(0.0);
            state.y_spring.retarget(10.0);
        }
    }

    /// Page candidates for a wiki query: index pages fuzzy-matched
    /// on title (empty query = most recent first).
    pub(crate) fn wiki_candidates(&self, query: &str, limit: usize) -> Vec<WikiCandidate> {
        // Non-empty queries go through the FTS index (ranked,
        // bounded) instead of loading every page on each keystroke.
        if !query.trim().is_empty()
            && let Some(index) = &self.index
            && let Ok(hits) = index.search(query, limit.saturating_mul(4).max(limit))
        {
            let mut seen: HashSet<String> = HashSet::new();
            let mut out: Vec<WikiCandidate> = hits
                .into_iter()
                .filter(|h| seen.insert(h.page_id.clone()) && !h.title.trim().is_empty())
                .map(|h| WikiCandidate {
                    file_path: h.file_path,
                    page_id: h.page_id,
                    title: h.title,
                })
                .collect();
            out.truncate(limit);
            if !out.is_empty() {
                return out;
            }
            // FTS found nothing: fall through to the fuzzy scan
            // (typo-tolerant matching FTS prefix search misses).
        }
        let pages: Vec<(String, String, String)> = if let Some(index) = &self.index {
            match index.list_pages() {
                Ok(pages) => pages
                    .into_iter()
                    .map(|p| (p.file_path, p.page_id, p.title))
                    .collect(),
                Err(_) => Vec::new(),
            }
        } else if let Some(storage) = &self.storage {
            match storage.list_pages() {
                Ok(pages) => pages
                    .into_iter()
                    .map(|p| {
                        (
                            storage.db_path().to_string_lossy().into_owned(),
                            p.id,
                            p.title,
                        )
                    })
                    .collect(),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        if query.trim().is_empty() {
            return pages
                .into_iter()
                .take(limit)
                .map(|(file_path, page_id, title)| WikiCandidate {
                    file_path,
                    page_id,
                    title,
                })
                .collect();
        }
        let mut scored: Vec<(i32, String, String, String)> = pages
            .into_iter()
            .filter_map(|(file, id, title)| {
                fuzzy_score(&title, query).map(|s| (s, file, id, title))
            })
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, file_path, page_id, title)| WikiCandidate {
                file_path,
                page_id,
                title,
            })
            .collect()
    }

    pub(crate) fn resolve_wiki_title(&mut self, title: &str) -> Option<WikiCandidate> {
        let needle = title.trim().to_lowercase();
        if let Some(cached) = self.wiki_title_cache.get(&needle) {
            return cached.clone();
        }
        let found = self
            .wiki_candidates("", usize::MAX)
            .into_iter()
            .find(|c| c.title.trim().to_lowercase() == needle);
        // Cache misses too (negative cache): broken-link hovers
        // for a missing title otherwise rescan the whole library
        // title list on every hover. Bounded like preview_cache.
        if self.wiki_title_cache.len() > 256 {
            self.wiki_title_cache.clear();
        }
        self.wiki_title_cache
            .insert(needle, found.clone());
        found
    }

    /// True when `path` canonicalizes inside the library root.
    /// Index rows come from the on-disk index DB: a crafted index
    /// must not be able to aim link navigation/previews at files
    /// outside the library (which would then be opened/migrated).
    pub(crate) fn file_inside_library(&self, path: &Path) -> bool {
        let Some(lib) = self.library_dir.as_ref() else {
            return false;
        };
        let (Ok(canon_lib), Ok(canon_path)) = (lib.canonicalize(), path.canonicalize()) else {
            return false;
        };
        canon_path.starts_with(&canon_lib)
    }

    /// Opens the `[[` popup when the caret just typed `[[`, or
    /// refreshes/closes it as the query text changes under it.
    /// Called after every text insertion/deletion in the editor.
    pub(crate) fn sync_link_popup(&mut self) {
        let cursor = self.doc.cursor();
        if self.link_popup.is_some() {
            let (block_path, query_start) = {
                let state = self.link_popup.as_ref().unwrap();
                (state.block_path, state.query_start)
            };
            if self
                .link_popup
                .as_ref()
                .is_some_and(|state| state.closing)
            {
                return;
            }
            let valid = cursor.block_index == block_path.block_index
                && cursor.column == block_path.column
                && cursor.byte_offset >= query_start + 2
                && self.doc.block_at_cursor_path(&block_path).is_some();
            if !valid {
                self.close_link_popup();
                return;
            }
            let text = self
                .doc
                .block_at_cursor_path(&block_path)
                .map(|b| b.plain_text())
                .unwrap_or_default();
            // `get` (not indexing): a stale query_start/caret from
            // a remapped cursor must close the popup, never panic
            // on a non-boundary or inverted range.
            let Some(typed) = text.get(query_start..cursor.byte_offset.min(text.len())) else {
                self.close_link_popup();
                return;
            };
            if typed.contains('\n') {
                self.close_link_popup();
                return;
            }
            if let Some(done) = typed.strip_prefix("[[") {
                if let Some(title) = done.strip_suffix("]]") {
                    // Typed a complete [[Title]]: convert on an
                    // exact title match, else just close.
                    if let Some(candidate) = self.resolve_wiki_title(title) {
                        self.activate_link_candidate(candidate, query_start, cursor.byte_offset);
                    } else {
                        self.close_link_popup();
                    }
                    return;
                }
                if done.contains(']') {
                    self.close_link_popup();
                    return;
                }
                let query = done.to_owned();
                let results = self.wiki_candidates(&query, 8);
                if let Some(state) = &mut self.link_popup {
                    state.results = results;
                    state.selected = 0;
                    state.start = 0;
                    state.version = next_version(&mut self.link_version_counter);
                }
                return;
            }
            self.close_link_popup();
            return;
        }
        // Opening: caret immediately after a fresh `[[` in a
        // textual block, no selection.
        if self.doc.has_selection() || cursor.byte_offset < 2 {
            return;
        }
        let Some(block) = self.doc.block_at_cursor_path(&cursor) else {
            return;
        };
        if matches!(
            block.kind,
            BlockKind::Code
                | BlockKind::Math
                | BlockKind::Diagram
                | BlockKind::Divider
                | BlockKind::Image
                | BlockKind::Audio
                | BlockKind::Video
                | BlockKind::File
                | BlockKind::Table
        ) {
            return;
        }
        let text = block.plain_text();
        let upto = text
            .get(..cursor.byte_offset.min(text.len()))
            .unwrap_or("");
        if !upto.ends_with("[[") {
            return;
        }
                let version = next_version(&mut self.link_version_counter);
        self.link_popup = Some(LinkPopupState {
            block_path: cursor,
            query_start: cursor.byte_offset - 2,
            results: self.wiki_candidates("", 8),
            selected: 0,
            start: 0,
            version,
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            sel_spring: Spring::sel(0.0),
            hover_anims: HashMap::new(),
            closing: false,
        });
    }

    fn activate_link_candidate(
        &mut self,
        candidate: WikiCandidate,
        query_start: usize,
        query_end: usize,
    ) {
        let path = self.doc.cursor();
        let mut span = editor_core::InlineSpan::new(candidate.title.clone());
        span.link = Some(LinkTarget::Page(candidate.page_id.clone()).href());
        self.doc
            .replace_block_range_with_span(&path, query_start, query_end, span);
        self.close_link_popup();
    }

    pub(crate) fn activate_link_popup_selection(&mut self) {
        let Some(state) = &self.link_popup else {
            return;
        };
        let Some(candidate) = state.results.get(state.selected).cloned() else {
            return;
        };
        let cursor = self.doc.cursor();
        self.activate_link_candidate(candidate, state.query_start, cursor.byte_offset);
    }

    /// Returns true when the key was consumed by the popup
    /// (navigation/selection), false to let the editor handle it
    /// (typing/backspace edit the query text in the document).
    pub(crate) fn handle_link_popup_key(&mut self, logical_key: Key) -> bool {
        if self.link_popup.as_ref().is_some_and(|s| s.closing) {
            return matches!(
                logical_key,
                Key::Named(
                    NamedKey::Enter
                        | NamedKey::Escape
                        | NamedKey::ArrowUp
                        | NamedKey::ArrowDown
                        | NamedKey::Tab
                )
            );
        }
        match logical_key {
            Key::Named(NamedKey::Escape) => {
                self.close_link_popup();
                true
            }
            Key::Named(NamedKey::Enter) | Key::Named(NamedKey::Tab) => {
                self.activate_link_popup_selection();
                true
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(state) = &mut self.link_popup {
                    let len = state.results.len();
                    if len > 0 {
                        state.selected = (state.selected + 1) % len;
                        state.version = next_version(&mut self.link_version_counter);
                        state.start = center_window_start(state.selected, len, 8);
                    }
                }
                true
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(state) = &mut self.link_popup {
                    let len = state.results.len();
                    if len > 0 {
                        state.selected = (state.selected + len - 1) % len;
                        state.version = next_version(&mut self.link_version_counter);
                        state.start = center_window_start(state.selected, len, 8);
                    }
                }
                true
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(state) = &mut self.link_popup {
                    let len = state.results.len();
                    if len > 0 {
                        state.selected = (state.selected + 8).min(len - 1);
                        state.version = next_version(&mut self.link_version_counter);
                        state.start = center_window_start(state.selected, len, 8);
                    }
                }
                true
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(state) = &mut self.link_popup {
                    state.selected = state.selected.saturating_sub(8);
                    state.version = next_version(&mut self.link_version_counter);
                    state.start = center_window_start(state.selected, state.results.len(), 8);
                }
                true
            }
            _ => false,
        }
    }

    /// Post-insert bookkeeping: typed `$…$` becomes inline math,
    /// then the `[[` popup opens/syncs. Called after character
    /// input, space, backspace and paste.
    pub(crate) fn after_text_insert(&mut self) {
        let path = self.doc.cursor();
        self.doc.convert_inline_math_in_block(&path);
        self.sync_link_popup();
    }

    // ----- Link navigation & preview -----

    /// Opens a page (switching files when needed) and optionally
    /// lands the caret in one of its blocks.
    pub(crate) fn open_page_at(
        &mut self,
        file_path: &str,
        page_id: &str,
        block_id: Option<&str>,
    ) -> bool {
        let file = PathBuf::from(file_path);
        let current = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
        if current.as_deref() != Some(file.as_path()) && !file.as_os_str().is_empty() {
            // Containment: link targets resolve through the index,
            // whose rows are disk data — refuse files outside the
            // library root instead of opening/migrating them.
            if !self.file_inside_library(&file) {
                eprintln!("Refusing link navigation outside the library: {file_path}");
                return false;
            }
            if !self.open_storage_at(file) {
                return false;
            }
        }
        if !self.switch_to_page(page_id) {
            return false;
        }
        if let Some(block_id) = block_id
            && let Some(idx) = self.doc.blocks().iter().position(|b| b.id == block_id)
        {
            self.doc.place_cursor(
                Cursor { block_index: idx, column: None, byte_offset: 0,
                },
                false,
            );
            self.desired_column = None;
        }
        self.panel_focus = PanelFocus::Editor;
        true
    }

    /// Navigates an internal link target. Returns false when the
    /// target cannot be resolved (broken) or is preview-only
    /// (citations) — callers then fall through to caret placement.
    pub(crate) fn navigate_to_link(&mut self, target: &LinkTarget) -> bool {
        match target {
            LinkTarget::Page(page_id) => self.open_page_by_id(page_id, None),
            LinkTarget::PageBlock { page, block } => self.open_page_by_id(page, Some(block)),
            LinkTarget::Wiki(title) => match self.resolve_wiki_title(title) {
                Some(candidate) => {
                    self.open_page_at(&candidate.file_path, &candidate.page_id, None)
                }
                None => false,
            },
            LinkTarget::Attachment(id) => {
                let exists = self
                    .storage
                    .as_ref()
                    .and_then(|s| s.get_attachment_info(id).ok().flatten())
                    .is_some();
                if exists {
                    self.open_attachment_externally(id);
                    true
                } else {
                    false
                }
            }
            LinkTarget::Citation(_) | LinkTarget::External(_) => false,
        }
    }

    fn open_page_by_id(&mut self, page_id: &str, block_id: Option<&str>) -> bool {
        // Same page (fast path, caret/block placement only).
        if self.page_id.as_deref() == Some(page_id) {
            if let Some(block_id) = block_id
                && let Some(idx) = self.doc.blocks().iter().position(|b| b.id == block_id)
            {
                self.doc.place_cursor(
                    Cursor { block_index: idx, column: None, byte_offset: 0,
                    },
                    false,
                );
                self.desired_column = None;
            }
            return true;
        }
        let file = self
            .index
            .as_ref()
            .and_then(|index| index.list_pages().ok())
            .and_then(|pages| {
                pages
                    .into_iter()
                    .find(|p| p.page_id == page_id)
                    .map(|p| p.file_path)
            });
        match file {
            Some(file) => self.open_page_at(&file, page_id, block_id),
            None => false,
        }
    }

    pub(crate) fn close_link_preview(&mut self) {
        if let Some(state) = &mut self.link_preview {
            state.closing = true;
            state.alpha_spring.retarget(0.0);
            state.y_spring.retarget(10.0);
        }
    }

    /// Builds preview lines for a hovered link (once per href;
    /// page text loads through the current/indexed storage).
    fn link_preview_content(&mut self, href: &str) -> (Vec<String>, bool) {
        if let Some(cached) = self.preview_cache.get(href) {
            return cached.clone();
        }
        let result = self.link_preview_content_uncached(href);
        if !result.1 {
            if self.preview_cache.len() > 32 {
                self.preview_cache.clear();
            }
            self.preview_cache
                .insert(href.to_string(), result.clone());
        }
        result
    }

    fn link_preview_content_uncached(&mut self, href: &str) -> (Vec<String>, bool) {
        let target = LinkTarget::parse(href);
        match &target {
            LinkTarget::External(url) => (vec![url.clone()], false),
            LinkTarget::Citation(key) => (vec![format!("[{key}]")], false),
            LinkTarget::Attachment(id) => {
                let name = self
                    .storage
                    .as_ref()
                    .and_then(|s| s.get_attachment_info(id).ok().flatten())
                    .map(|(name, _)| name);
                match name {
                    Some(name) => (vec![format!("Attachment · {name}")], false),
                    None => (vec!["Attachment unavailable".to_owned()], true),
                }
            }
            LinkTarget::Page(_) | LinkTarget::PageBlock { .. } | LinkTarget::Wiki(_) => {
                let resolved: Option<(PathBuf, String)> = match &target {
                    LinkTarget::Page(id) | LinkTarget::PageBlock { page: id, .. } => {
                        let id = id.clone();
                        if self.page_id.as_deref() == Some(id.as_str()) {
                            Some((
                                self.storage
                                    .as_ref()
                                    .map(|s| s.db_path().to_path_buf())
                                    .unwrap_or_default(),
                                id,
                            ))
                        } else {
                            self.index
                                .as_ref()
                                .and_then(|index| index.list_pages().ok())
                                .and_then(|pages| {
                                    pages
                                        .into_iter()
                                        .find(|p| p.page_id == id)
                                        .map(|p| (PathBuf::from(p.file_path), p.page_id))
                                })
                        }
                    }
                    LinkTarget::Wiki(title) => self
                        .resolve_wiki_title(title)
                        .map(|c| (PathBuf::from(c.file_path), c.page_id)),
                    _ => None,
                };
                let Some((file, page_id)) = resolved else {
                    return (
                        vec![
                            "⚠ Broken link".to_owned(),
                            format!("Target not found: {href}"),
                        ],
                        true,
                    );
                };
                let page = if self.page_id.as_deref() == Some(page_id.as_str()) {
                    self.storage
                        .as_ref()
                        .and_then(|s| s.get_page(&page_id).ok().flatten())
                } else if self.file_inside_library(&file) {
                    // Read-only: a hover preview must never run
                    // migrations/WAL writes on the target file.
                    Workspace::open_read_only(&file)
                        .ok()
                        .and_then(|ws| ws.get_page(&page_id).ok().flatten())
                } else {
                    None
                };
                match page {
                    Some(page) => {
                        let mut lines = vec![if page.title.trim().is_empty() {
                            "Untitled".to_owned()
                        } else {
                            page.title.clone()
                        }];
                        let mut snippet = String::new();
                        for block in &page.blocks {
                            let text = block.plain_text().trim().to_owned();
                            if !text.is_empty() {
                                if !snippet.is_empty() {
                                    snippet.push(' ');
                                }
                                snippet.push_str(&text);
                            }
                            if snippet.chars().count() > 240 {
                                break;
                            }
                        }
                        if !snippet.trim().is_empty() {
                            let snippet: String = snippet.chars().take(240).collect();
                            lines.push(snippet);
                        }
                        (lines, false)
                    }
                    None => (
                        vec![
                            "⚠ Broken link".to_owned(),
                            format!("Target not found: {href}"),
                        ],
                        true,
                    ),
                }
            }
        }
    }

    /// Mouse-hover driver for the preview card: shows/fades/moves
    /// the card to match the link under the pointer. Returns true
    /// when a redraw is warranted.
    pub(crate) fn update_link_preview(&mut self, lx: f32, ly: f32) -> bool {
        if self.database_focused || self.settings_open {
            if self.link_preview.is_some() {
                self.close_link_preview();
                return true;
            }
            return false;
        }
        let hit = self
            .renderer
            .as_ref()
            .and_then(|r| r.link_rect_at_point(lx, ly));
        let Some((x, y, _w, h, href)) = hit else {
            if self.link_preview.is_some() {
                self.close_link_preview();
                return true;
            }
            return false;
        };
        let same = self
            .link_preview
            .as_ref()
            .is_some_and(|s| s.href == href && !s.closing);
        if same {
            if let Some(state) = &mut self.link_preview {
                let moved = (state.x - x).abs() > 0.5 || (state.y - (y + h)).abs() > 0.5;
                state.x = x;
                state.y = y + h;
                return moved;
            }
            return false;
        }
        // New target (or reopening mid-close): fresh copy springs.
        let (lines, broken) = self.link_preview_content(&href);
        let version = next_version(&mut self.link_version_counter);
        self.link_preview = Some(LinkPreviewState {
            href,
            x,
            y: y + h,
            lines,
            broken,
            version,
            alpha_spring: Spring::popup_in(),
            y_spring: Spring::popup_y(),
            closing: false,
        });
        true
    }

    // ----- Inspector data (properties / backlinks) -----

    /// Reloads page meta/tags/flags, backlinks and broken-link
    /// state for the current page. Called on page switch and
    /// after each successful save.
    pub(crate) fn refresh_inspector(&mut self) {
        // Preview snippets may now be stale (target edited/deleted).
        self.preview_cache.clear();
        self.wiki_title_cache.clear();
        let Some(page_id) = self.page_id.clone() else {
            self.page_meta.clear();
            self.page_tags.clear();
            self.page_flags = (false, false);
            self.cover_id = None;
            self.cover_trim = None;
            self.cover_focal_x = 0.5;
            self.cover_focal_y = 0.5;
            self.cover_zoom = 1.0;
            self.cover_anim = Spring::sel(0.0);
            self.title_edit = None;
            self.page_backlinks.clear();
            self.broken_link_hrefs.clear();
            return;
        };
        if let Some(storage) = &self.storage {
            self.page_meta = storage.get_page_meta(&page_id).unwrap_or_default();
            self.page_tags = storage.list_page_tags(&page_id).unwrap_or_default();
            self.page_flags = storage
                .page_flags(&page_id)
                .ok()
                .flatten()
                .unwrap_or((false, false));
        }
        self.load_cover_state();
        if let Some(index) = &self.index {
            self.page_backlinks = index.backlinks_to(&page_id).unwrap_or_default();
            self.broken_links_all = index.broken_links().unwrap_or_default();
        } else {
            self.page_backlinks.clear();
            self.broken_links_all.clear();
        }
        // Broken hrefs among this page's outgoing links: index
        // verdicts plus immediate local checks (wiki titles and
        // page ids against the current file + index titles).
        let mut broken: HashSet<String> = HashSet::new();
        for link in &self.broken_links_all {
            if link.source_page_id == page_id {
                broken.insert(link.href.clone());
            }
        }
        // One index scan + one storage scan, shared below — the
        // per-span checks are pure set lookups (previously each
        // missing-id span re-ran `list_pages()`).
        let index_pages = self
            .index
            .as_ref()
            .and_then(|i| i.list_pages().ok())
            .unwrap_or_default();
        let mut known_titles: HashSet<String> =
            index_pages.iter().map(|p| p.title.clone()).collect();
        let mut known_pages: HashSet<String> =
            index_pages.iter().map(|p| p.page_id.clone()).collect();
        if let Some(storage) = &self.storage
            && let Ok(pages) = storage.list_pages()
        {
            known_titles.extend(pages.iter().map(|p| p.title.clone()));
            known_pages.extend(pages.iter().map(|p| p.id.clone()));
        }
        for block in self.doc.blocks() {
            for span in &block.content {
                let Some(target) = span.link_target() else {
                    continue;
                };
                let is_broken = match &target {
                    LinkTarget::Wiki(title) => !known_titles.contains(title),
                    LinkTarget::Page(id) => !known_pages.contains(id),
                    LinkTarget::PageBlock { page, block } => {
                        !known_pages.contains(page)
                            || (self.page_id.as_deref() == Some(page.as_str())
                                && !self.doc.blocks().iter().any(|b| &b.id == block))
                    }
                    _ => false,
                };
                if is_broken {
                    broken.insert(target.href());
                }
            }
        }
        self.broken_link_hrefs = broken;
        self.bump_meta_versions();
    }

    /// Row ids of the inspector panels, in display order (shared
    /// by the view builders, keyboard navigation and scrolling).
    pub(crate) fn inspector_row_ids(&self, item: PanelItem) -> Vec<String> {
        match item {
            PanelItem::Properties => {
                let mut ids = vec![
                    "meta:favorite".to_owned(),
                    "meta:archived".to_owned(),
                    "meta:tags".to_owned(),
                ];
                ids.extend(self.page_meta.keys().map(|k| format!("meta:prop:{k}")));
                ids.push("meta:add".to_owned());
                ids
            }
            PanelItem::Backlinks => {
                let mut ids = vec!["meta:section:backlinks".to_owned()];
                ids.extend((0..self.page_backlinks.len()).map(|i| format!("backlink:{i}")));
                ids.push("meta:section:broken".to_owned());
                ids.extend((0..self.broken_links_all.len()).map(|i| format!("brokenlink:{i}")));
                ids
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn activate_meta_row(&mut self, node_id: &str) {
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        if node_id == "meta:favorite" {
            let next = !self.page_flags.0;
            if let Some(storage) = &mut self.storage {
                let _ = storage.set_page_favorite(&page_id, next);
            }
            self.page_flags.0 = next;
            self.bump_meta_versions();
            return;
        }
        if node_id == "meta:archived" {
            let next = !self.page_flags.1;
            if let Some(storage) = &mut self.storage {
                let _ = storage.set_page_archived(&page_id, next);
            }
            self.page_flags.1 = next;
            self.bump_meta_versions();
            return;
        }
        if node_id == "meta:cover" {
            self.pick_cover_image();
            return;
        }
        let key = if node_id == "meta:tags" {
            "tags"
        } else if node_id == "meta:add" {
            ""
        } else if let Some(k) = node_id.strip_prefix("meta:prop:") {
            k
        } else {
            return;
        };
        let buffer = if node_id == "meta:add" {
            String::new()
        } else if key == "tags" {
            self.page_tags.join(", ")
        } else {
            self.page_meta
                .get(key)
                .map(|v| match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default()
        };
        if !self.begin_modal_field() {
            return;
        }
        self.meta_glide.clear();
        self.meta_edit = Some(MetaEditState {
            key: key.to_owned(),
            buffer,
            sel: None,
            history: FieldHistory::default(),
            alpha_spring: Spring::popup_in(),
        });
        self.bump_meta_versions();
    }

    pub(crate) fn activate_inspector_row(&mut self, node_id: &str) {
        if node_id.starts_with("meta:") {
            self.activate_meta_row(node_id);
        } else if let Some(i) = node_id
            .strip_prefix("backlink:")
            .and_then(|s| s.parse::<usize>().ok())
        {
            if let Some(link) = self.page_backlinks.get(i).cloned() {
                self.open_page_at(
                    &link.file_path,
                    &link.source_page_id,
                    Some(&link.source_block_id),
                );
            }
        } else if let Some(i) = node_id
            .strip_prefix("brokenlink:")
            .and_then(|s| s.parse::<usize>().ok())
            && let Some(link) = self.broken_links_all.get(i).cloned() {
                self.open_page_at(
                    &link.file_path,
                    &link.source_page_id,
                    Some(&link.source_block_id),
                );
            }
    }

    /// Keyboard navigation for the Properties/Backlinks panels:
    /// arrows move, Enter activates, Delete removes a property.
    pub(crate) fn handle_inspector_key(&mut self, side: PanelSide, logical_key: Key) {
        let item = match side {
            PanelSide::Left => self.left_panel.item,
            PanelSide::Right => self.right_panel.item,
        };
        let Some(item) = item else { return };
        let ids = self.inspector_row_ids(item);
        let current = self
            .selected_node
            .as_ref()
            .and_then(|id| ids.iter().position(|r| r == id));
        let bump = |app: &mut App| {
            app.inspector_version += 1;
            app.sidebar_version += 1;
            app.right_version += 1;
        };
        match logical_key {
            Key::Named(NamedKey::F6) => self.cycle_panel_focus(),
            Key::Named(NamedKey::Tab) | Key::Named(NamedKey::Escape) => {
                self.panel_focus = PanelFocus::Editor;
                bump(self);
            }
            Key::Named(NamedKey::ArrowDown) => {
                if !ids.is_empty() {
                    let pos = (current.unwrap_or(0) + 1) % ids.len();
                    self.selected_node = Some(ids[pos].clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if !ids.is_empty() {
                    let pos = (current.unwrap_or(0) + ids.len() - 1) % ids.len();
                    self.selected_node = Some(ids[pos].clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(first) = ids.first() {
                    self.selected_node = Some(first.clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(last) = ids.last() {
                    self.selected_node = Some(last.clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::PageDown) => {
                if !ids.is_empty() {
                    let pos = (current.unwrap_or(0) + 10).min(ids.len() - 1);
                    self.selected_node = Some(ids[pos].clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if !ids.is_empty() {
                    let pos = current.unwrap_or(0).saturating_sub(10);
                    self.selected_node = Some(ids[pos].clone());
                    self.ensure_selected_visible_for(side);
                    bump(self);
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(id) = self.selected_node.clone() {
                    self.activate_inspector_row(&id);
                }
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(id) = self.selected_node.clone()
                    && let Some(key) = id.strip_prefix("meta:prop:")
                {
                    if let (Some(storage), Some(page_id)) =
                        (&mut self.storage, self.page_id.clone())
                    {
                        let _ = storage.delete_page_meta(&page_id, key);
                    }
                    self.refresh_inspector();
                }
            }
            _ => {}
        }
    }

    // ----- page cover + header title -----

    /// Syncs cover state from page meta (called on inspector
    /// refresh). Untrusted values are clamped; the band animation
    /// snaps only when cover presence changes (page switches reset
    /// it beforehand in `switch_to_page`).
    pub(crate) fn load_cover_state(&mut self) {
        let get_f = |meta: &std::collections::BTreeMap<String, serde_json::Value>, k: &str| {
            meta.get(k).and_then(|v| v.as_f64())
        };
        self.cover_id = self
            .page_meta
            .get("cover")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
            .filter(|s| !s.is_empty());
        self.cover_focal_x = get_f(&self.page_meta, "cover_x").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        self.cover_focal_y = get_f(&self.page_meta, "cover_y").unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        self.cover_zoom = get_f(&self.page_meta, "cover_zoom").unwrap_or(1.0).clamp(1.0, 4.0) as f32;
        self.cover_trim = self
            .page_meta
            .get("cover_trim_v2")
            .and_then(|v| v.as_array())
            .and_then(|a| {
                if a.len() == 4 {
                    Some([
                        a[0].as_f64()?.clamp(0.0, 1.0) as f32,
                        a[1].as_f64()?.clamp(0.0, 1.0) as f32,
                        a[2].as_f64()?.clamp(0.0, 1.0) as f32,
                        a[3].as_f64()?.clamp(0.0, 1.0) as f32,
                    ])
                } else {
                    None
                }
            })
            .filter(|t| t[2] > t[0] && t[3] > t[1] && *t != [0.0, 0.0, 1.0, 1.0]);
        let target = if self.cover_id.is_some() { 1.0 } else { 0.0 };
        if self.cover_anim.target != target {
            self.cover_anim = Spring::sel(target);
        }
        // First sight of this cover: measure transparent borders
        // once and persist the trim (no-op when already stored).
        self.ensure_cover_trim();
    }

    /// Writes cover state back to page meta (or deletes the keys
    /// when the page has no cover). Attachment bytes stay in the
    /// store on remove — other pages may reference the same id.
    /// Schedules a debounced cover persist (wheel zoom fires a
    /// persist per tick; 300 ms of quiet coalesces them into one
    /// batched meta transaction). Flushed by `sync_storage`, on
    /// page switch, and on quit.
    pub(crate) fn persist_cover(&mut self) {
        self.cover_persist_deadline = Some(Instant::now() + Duration::from_millis(300));
    }

    /// Writes any pending debounced cover state immediately.
    pub(crate) fn flush_cover_persist(&mut self) {
        if self.cover_persist_deadline.take().is_some() {
            self.persist_cover_now();
        }
    }

    pub(crate) fn persist_cover_now(&mut self) {
        self.cover_persist_deadline = None;
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        let Some(storage) = &mut self.storage else {
            return;
        };
        match &self.cover_id {
            Some(id) => {
                let trim = self.cover_trim.unwrap_or([0.0, 0.0, 1.0, 1.0]);
                let entries = vec![
                    ("cover".to_owned(), serde_json::json!(id)),
                    ("cover_x".to_owned(), serde_json::json!(self.cover_focal_x)),
                    ("cover_y".to_owned(), serde_json::json!(self.cover_focal_y)),
                    ("cover_zoom".to_owned(), serde_json::json!(self.cover_zoom)),
                    (
                        "cover_trim_v2".to_owned(),
                        serde_json::json!([trim[0], trim[1], trim[2], trim[3]]),
                    ),
                ];
                let _ = storage.set_page_meta_batch(&page_id, &entries);
                // Drop the pre-v2 trim key (looser alpha threshold).
                let _ = storage.delete_page_meta(&page_id, "cover_trim");
            }
            None => {
                let _ = storage.delete_page_meta_batch(
                    &page_id,
                    &[
                        "cover",
                        "cover_x",
                        "cover_y",
                        "cover_zoom",
                        "cover_trim",
                        "cover_trim_v2",
                    ],
                );
            }
        }
        self.inspector_version += 1;
    }

    /// Drops title-caret glide state (edit ended or page switched).
    pub(crate) fn clear_title_caret_anim(&mut self) {
        self.title_glide.clear();
    }

    /// Starts inline editing of the page name in the header.
    pub(crate) fn begin_title_edit(&mut self) {
        if self.title_edit.is_some() {
            return;
        }
        if !self.begin_modal_field() {
            return;
        }
        let buffer = self.page_title.clone();
        let caret = buffer.len();
        self.clear_title_caret_anim();
        self.title_last_seen = buffer.clone();
        self.title_persist_deadline = None;
        self.title_edit = Some(TitleEditState {
            buffer,
            caret,
            anchor: None,
            history: FieldHistory::default(),
        });
    }

    /// Ends the header title edit. The title itself autosaves
    /// while typing (`flush_title_autosave`, debounced in
    /// `sync_storage` like document blocks — the title is just
    /// another field on the page, with no commit/cancel
    /// ceremony); ending the edit (Enter, Esc, click-away, page
    /// switch) flushes any pending autosave and runs the
    /// deferred .templ filename sync once.
    pub(crate) fn commit_title_edit(&mut self) {
        let Some(edit) = self.title_edit.take() else {
            return;
        };
        self.title_persist_deadline = None;
        self.persist_title_from_buffer(&edit.buffer);
        self.finish_title_file_sync();
    }

    /// Saves the current title buffer's effective name to the
    /// DB (cheap UPDATE only: no file rename, no index/tree
    /// churn — that runs once at edit end). Blank saves as
    /// "Untitled"; control characters are skipped (typed input
    /// filters them; pasted text is single-lined). Returns
    /// whether the DB title changed.
    fn persist_title_from_buffer(&mut self, buffer: &str) -> bool {
        let name = effective_title_name(buffer);
        if name == self.page_title {
            return false;
        }
        if name.chars().any(|c| c.is_control()) {
            eprintln!("Not saving page name with control characters: {name:?}");
            return false;
        }
        let Some(page_id) = self.page_id.clone() else {
            return false;
        };
        let saved = match &mut self.storage {
            Some(storage) => match storage.rename_page(&page_id, &name) {
                Ok(changed) => changed,
                Err(e) => {
                    eprintln!("Title autosave rename_page failed: {e}");
                    false
                }
            },
            None => false,
        };
        if !saved {
            return false;
        }
        // rename_page bumps the stored revision; refresh ours
        // so the external-change check / next block autosave
        // doesn't mistake our own rename for an external edit.
        if let Some(storage) = &self.storage
            && let Ok(Some(rev)) = storage.page_revision(&page_id)
        {
            self.page_revision = rev;
        }
        self.page_title = name.clone();
        if let Some(window) = &self.window {
            window.set_title(&format!("Mini GPU Editor — {name}"));
        }
        self.title_file_dirty = true;
        true
    }

    /// Debounced title autosave, flushed from `sync_storage`
    /// beside the block autosave: any observed buffer change
    /// (typing, paste, IME, field undo) re-arms the 300ms
    /// deadline; `force` (quit) flushes immediately. Must run
    /// before the external-edit check so the revision refresh
    /// in `persist_title_from_buffer` lands first.
    pub(crate) fn flush_title_autosave(&mut self, force: bool) {
        let Some(edit) = &self.title_edit else {
            self.title_persist_deadline = None;
            return;
        };
        let buffer = edit.buffer.clone();
        let now = Instant::now();
        if buffer != self.title_last_seen {
            self.title_last_seen = buffer.clone();
            self.title_persist_deadline = Some(now + SAVE_DEBOUNCE);
        }
        let due = force || self.title_persist_deadline.is_some_and(|d| now >= d);
        if !due {
            return;
        }
        if effective_title_name(&buffer) == self.page_title {
            self.title_persist_deadline = None;
            return;
        }
        if self.persist_title_from_buffer(&buffer) {
            self.title_persist_deadline = None;
        } else {
            // Retry shortly (e.g. DB locked); the next buffer
            // change re-arms at the normal debounce.
            self.title_persist_deadline = Some(now + Duration::from_secs(1));
        }
    }

    /// Deferred filename sync for autosaved titles: reindex,
    /// rename the .templ file to match the (sanitized) title,
    /// and rebuild the tree/inspector once. Runs when title
    /// editing ends; a failure here never un-saves the DB title.
    pub(crate) fn finish_title_file_sync(&mut self) {
        if !self.title_file_dirty {
            return;
        }
        self.title_file_dirty = false;
        let Some(old_path) = self.storage.as_ref().map(|s| s.db_path().to_path_buf()) else {
            return;
        };
        if let Some(index) = &mut self.index
            && let Err(e) = index.refresh_file(&old_path)
        {
            eprintln!("refresh_file failed: {e}");
        }
        let page_title = self.page_title.clone();
        if let Some(stem) = title_file_stem(&page_title)
            && old_path.file_stem().and_then(|s| s.to_str()) != Some(stem.as_str())
            && let Some(dir) = old_path.parent()
        {
            let new_path = unique_templ_path(dir, &stem, &old_path);
            if new_path != old_path {
                self.rename_open_file(&old_path, &new_path);
            }
        }
        self.rebuild_library_tree();
        self.refresh_inspector();
    }

    /// Renames a page in the currently open file and propagates it
    /// everywhere immediately: DB title, window title (when it's
    /// the open page), a synchronous index refresh (sidebar tree,
    /// switcher/search, backlink labels read the index — the
    /// background indexer would otherwise lag ~1s), a rebuild of
    /// the library tree + inspector, and the `.templ` file itself
    /// renamed to match the title (sanitized, collision-suffixed,
    /// with rollback if the reopen fails).
    pub(crate) fn apply_page_rename_everywhere(&mut self, page_id: &str, name: &str) {
        let Some(old_path) = self.storage.as_ref().map(|s| s.db_path().to_path_buf()) else {
            return;
        };
        if let Some(storage) = &mut self.storage
            && let Err(e) = storage.rename_page(page_id, name)
        {
            eprintln!("rename_page failed: {e}");
            return;
        }
        // rename_page bumps the stored revision; refresh our
        // known revision so the next autosave doesn't conflict.
        if self.page_id.as_deref() == Some(page_id)
            && let Some(storage) = &self.storage
            && let Ok(Some(rev)) = storage.page_revision(page_id)
        {
            self.page_revision = rev;
        }
        if self.page_id.as_deref() == Some(page_id) {
            self.page_title = name.to_owned();
            if let Some(window) = &self.window {
                window.set_title(&format!("Mini GPU Editor — {name}"));
            }
        }
        // Synchronous reindex so every index-backed surface shows
        // the new name now, not on the watcher's next pass.
        if let Some(index) = &mut self.index
            && let Err(e) = index.refresh_file(&old_path)
        {
            eprintln!("refresh_file failed: {e}");
        }
        // Rename the .templ file to match (always, per user choice;
        // multi-page files follow the latest rename).
        if let Some(stem) = title_file_stem(name)
            && old_path.file_stem().and_then(|s| s.to_str()) != Some(stem.as_str())
            && let Some(dir) = old_path.parent()
        {
            let new_path = unique_templ_path(dir, &stem, &old_path);
            if new_path != old_path {
                self.rename_open_file(&old_path, &new_path);
            }
        }
        // Full synchronous sync done here (sidebar renames):
        // no deferred title filename sync remains outstanding.
        self.title_file_dirty = false;
        self.rebuild_library_tree();
        self.refresh_inspector();
    }

    /// Closes the workspace, renames the DB file trio
    /// (`.templ`/`-wal`/`-shm`), reopens at the new path, remaps
    /// saved page views, and rekeys the index. Rolls back (rename
    /// back + reopen) if the new path fails to open.
    pub(crate) fn rename_open_file(&mut self, old_path: &Path, new_path: &Path) {
        fn sidecar(p: &Path, suffix: &str) -> PathBuf {
            PathBuf::from(format!("{}{suffix}", p.to_string_lossy()))
        }
        self.storage = None;
        let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut failed = false;
        for suffix in ["", "-wal", "-shm"] {
            let from = sidecar(old_path, suffix);
            if from.exists() {
                let to = sidecar(new_path, suffix);
                match std::fs::rename(&from, &to) {
                    Ok(()) => moved.push((from, to)),
                    Err(e) => {
                        eprintln!("Failed to rename cover file {}: {e}", from.display());
                        failed = true;
                    }
                }
            }
        }
        if !failed
            && let Ok(ws) = Workspace::open(new_path)
        {
            self.storage = Some(ws);
            // Remap saved views from the old path to the new one.
            let stale: Vec<(PathBuf, String)> = self
                .page_views
                .keys()
                .filter(|(p, _)| p == old_path)
                .cloned()
                .collect();
            for (p, id) in stale {
                if let Some(v) = self.page_views.remove(&(p, id.clone())) {
                    self.page_views.insert((new_path.to_path_buf(), id), v);
                }
            }
            for key in self.page_view_order.iter_mut().filter(|(p, _)| p == old_path) {
                key.0 = new_path.to_path_buf();
            }
            // Back/forward history entries reference the file too.
            for entry in self
                .history_back
                .iter_mut()
                .chain(self.history_forward.iter_mut())
                .chain(self.pending_history_prev.iter_mut())
            {
                if entry.file == old_path {
                    entry.file = new_path.to_path_buf();
                }
            }
            if let Some(index) = &mut self.index {
                let _ = index.remove_file(old_path);
                if let Err(e) = index.refresh_file(new_path) {
                    eprintln!("refresh_file failed: {e}");
                }
            }
            return;
        }
        // Roll back: move everything back and reopen the old path.
        eprintln!(
            "Failed to reopen renamed file {}; rolling back",
            new_path.display()
        );
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
        if let Ok(ws) = Workspace::open(old_path) {
            self.storage = Some(ws);
        }
        if let Some(index) = &mut self.index
            && let Err(e) = index.refresh_file(old_path)
        {
            eprintln!("refresh_file failed: {e}");
        }
    }

    /// Inline page-name editing keys (modal, like sidebar rename).
    pub(crate) fn handle_title_edit_key(&mut self, logical_key: Key) {
        // Ctrl/Super word ops, select-all, and field-local
        // undo/redo act on the field itself; other Ctrl letters
        // are swallowed instead of inserting the letter.
        // Non-word keys (Enter, Esc, Home/End) fall through to
        // the normal match below.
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
            match &logical_key {
                Key::Character(s) => {
                    let shift = self.modifiers.shift_key();
                    match s.to_lowercase().as_str() {
                        "v" => {
                            let text = single_line(&self.clipboard_text());
                            if !text.is_empty()
                                && let Some(edit) = &mut self.title_edit
                            {
                                caret_field_insert(
                                    &mut edit.buffer,
                                    &mut edit.caret,
                                    &mut edit.anchor,
                                    &mut edit.history,
                                    &text,
                                );
                            }
                        }
                        "c" => {
                            let text = self
                                .title_edit
                                .as_ref()
                                .map(|e| caret_selection_text(&e.buffer, e.caret, e.anchor))
                                .unwrap_or_default();
                            if !text.is_empty() {
                                self.set_clipboard_text(&text);
                            }
                        }
                        "x" => {
                            let text = self
                                .title_edit
                                .as_ref()
                                .map(|e| caret_selection_text(&e.buffer, e.caret, e.anchor))
                                .unwrap_or_default();
                            if !text.is_empty() {
                                self.set_clipboard_text(&text);
                                if let Some(edit) = &mut self.title_edit {
                                    edit.history.record(
                                        &edit.buffer,
                                        edit.caret,
                                        edit.anchor,
                                        FieldEditKind::Delete,
                                    );
                                    take_caret_selection(
                                        &mut edit.buffer,
                                        &mut edit.caret,
                                        &mut edit.anchor,
                                    );
                                }
                            }
                        }
                        _ => {
                    if let Some(edit) = &mut self.title_edit {
                        match s.to_lowercase().as_str() {
                            "a" => {
                                edit.anchor = Some(0);
                                edit.caret = edit.buffer.len();
                                edit.history.break_coalescing();
                            }
                            "z" if shift => {
                                let mut caret = edit.caret;
                                let mut anchor = edit.anchor;
                                edit.history.redo(&mut edit.buffer, &mut caret, &mut anchor);
                                edit.caret = caret;
                                edit.anchor = anchor;
                            }
                            "z" => {
                                let mut caret = edit.caret;
                                let mut anchor = edit.anchor;
                                edit.history.undo(&mut edit.buffer, &mut caret, &mut anchor);
                                edit.caret = caret;
                                edit.anchor = anchor;
                            }
                            "y" => {
                                let mut caret = edit.caret;
                                let mut anchor = edit.anchor;
                                edit.history.redo(&mut edit.buffer, &mut caret, &mut anchor);
                                edit.caret = caret;
                                edit.anchor = anchor;
                            }
                            _ => {}
                        }
                    }
                        }
                    }
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(edit) = &mut self.title_edit {
                        let from = word_left_offset(&edit.buffer, edit.caret);
                        if sel_range(edit.caret, edit.anchor).is_some() || from < edit.caret {
                            edit.history
                                .record(&edit.buffer, edit.caret, edit.anchor, FieldEditKind::Delete);
                            if !take_caret_selection(
                                &mut edit.buffer,
                                &mut edit.caret,
                                &mut edit.anchor,
                            ) {
                                edit.buffer.replace_range(from..edit.caret, "");
                                edit.caret = from;
                            }
                        }
                    }
                }
                Key::Named(NamedKey::Delete) => {
                    if let Some(edit) = &mut self.title_edit {
                        let to = word_right_offset(&edit.buffer, edit.caret);
                        if sel_range(edit.caret, edit.anchor).is_some() || to > edit.caret {
                            edit.history
                                .record(&edit.buffer, edit.caret, edit.anchor, FieldEditKind::Delete);
                            if !take_caret_selection(
                                &mut edit.buffer,
                                &mut edit.caret,
                                &mut edit.anchor,
                            ) {
                                edit.buffer.replace_range(edit.caret..to, "");
                            }
                        }
                    }
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    if let Some(edit) = &mut self.title_edit {
                        let extend = self.modifiers.shift_key();
                        if extend && edit.anchor.is_none() {
                            edit.anchor = Some(edit.caret);
                        }
                        edit.caret = word_left_offset(&edit.buffer, edit.caret);
                        if !extend {
                            edit.anchor = None;
                        }
                        edit.history.break_coalescing();
                    }
                }
                Key::Named(NamedKey::ArrowRight) => {
                    if let Some(edit) = &mut self.title_edit {
                        let extend = self.modifiers.shift_key();
                        if extend && edit.anchor.is_none() {
                            edit.anchor = Some(edit.caret);
                        }
                        edit.caret = word_right_offset(&edit.buffer, edit.caret);
                        if !extend {
                            edit.anchor = None;
                        }
                        edit.history.break_coalescing();
                    }
                }
                _ => {}
            }
            return;
        }
        match logical_key {
            // Enter/Esc end the edit like leaving any page
            // field: the name already autosaved while typing
            // (blank saves as "Untitled"); ending flushes the
            // pending debounce and syncs the filename once.
            // Esc has no cancel/revert semantics for titles.
            Key::Named(NamedKey::Enter) => {
                self.commit_title_edit();
            }
            Key::Named(NamedKey::Escape) => {
                self.commit_title_edit();
                self.clear_title_caret_anim();
            }
            // Space arrives as NamedKey::Space, not Character.
            Key::Named(NamedKey::Space) => {
                if let Some(edit) = &mut self.title_edit {
                    caret_field_insert(
                        &mut edit.buffer,
                        &mut edit.caret,
                        &mut edit.anchor,
                        &mut edit.history,
                        " ",
                    );
                }
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(edit) = &mut self.title_edit {
                    let from = prev_char_boundary(&edit.buffer, edit.caret);
                    if sel_range(edit.caret, edit.anchor).is_some() || from < edit.caret {
                        edit.history
                            .record(&edit.buffer, edit.caret, edit.anchor, FieldEditKind::Delete);
                        if !take_caret_selection(
                            &mut edit.buffer,
                            &mut edit.caret,
                            &mut edit.anchor,
                        ) {
                            edit.buffer.replace_range(from..edit.caret, "");
                            edit.caret = from;
                        }
                    }
                }
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(edit) = &mut self.title_edit {
                    let to = next_char_boundary(&edit.buffer, edit.caret);
                    if sel_range(edit.caret, edit.anchor).is_some() || to > edit.caret {
                        edit.history
                            .record(&edit.buffer, edit.caret, edit.anchor, FieldEditKind::Delete);
                        if !take_caret_selection(
                            &mut edit.buffer,
                            &mut edit.caret,
                            &mut edit.anchor,
                        ) {
                            edit.buffer.replace_range(edit.caret..to, "");
                        }
                    }
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if let Some(edit) = &mut self.title_edit {
                    let extend = self.modifiers.shift_key();
                    match sel_range(edit.caret, edit.anchor) {
                        Some((start, _)) if !extend => {
                            edit.caret = start;
                            edit.anchor = None;
                        }
                        _ => {
                            if extend && edit.anchor.is_none() {
                                edit.anchor = Some(edit.caret);
                            }
                            edit.caret = prev_char_boundary(&edit.buffer, edit.caret);
                        }
                    }
                    edit.history.break_coalescing();
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(edit) = &mut self.title_edit {
                    let extend = self.modifiers.shift_key();
                    match sel_range(edit.caret, edit.anchor) {
                        Some((_, end)) if !extend => {
                            edit.caret = end;
                            edit.anchor = None;
                        }
                        _ => {
                            if extend && edit.anchor.is_none() {
                                edit.anchor = Some(edit.caret);
                            }
                            edit.caret = next_char_boundary(&edit.buffer, edit.caret);
                        }
                    }
                    edit.history.break_coalescing();
                }
            }
            Key::Named(NamedKey::Home) => {
                if let Some(edit) = &mut self.title_edit {
                    let extend = self.modifiers.shift_key();
                    if extend && edit.anchor.is_none() {
                        edit.anchor = Some(edit.caret);
                    }
                    edit.caret = 0;
                    if !extend {
                        edit.anchor = None;
                    }
                    edit.history.break_coalescing();
                }
            }
            Key::Named(NamedKey::End) => {
                if let Some(edit) = &mut self.title_edit {
                    let extend = self.modifiers.shift_key();
                    if extend && edit.anchor.is_none() {
                        edit.anchor = Some(edit.caret);
                    }
                    edit.caret = edit.buffer.len();
                    if !extend {
                        edit.anchor = None;
                    }
                    edit.history.break_coalescing();
                }
            }
            Key::Character(s) => {
                if let Some(edit) = &mut self.title_edit {
                    let text: String = s.chars().filter(|c| !c.is_control()).collect();
                    if !text.is_empty() {
                        caret_field_insert(
                            &mut edit.buffer,
                            &mut edit.caret,
                            &mut edit.anchor,
                            &mut edit.history,
                            &text,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    /// Inline property editing keys (modal, like sidebar rename):
    /// Enter commits, Esc cancels (both fade the edit out).
    pub(crate) fn handle_meta_edit_key(&mut self, logical_key: Key) {
        // While the close fade runs, keys are done: Enter has
        // already committed, Esc just drops the state.
        if self
            .meta_edit
            .as_ref()
            .is_some_and(|edit| edit.alpha_spring.target == 0.0)
        {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.meta_edit = None;
            }
            return;
        }
        // Ctrl/Super chords: select-all, field-local undo/redo,
        // and word-left deletion from the end of the buffer
        // (this editor has no caret; Delete/arrows have nothing
        // forward to act on).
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
                if let Some(edit) = &mut self.meta_edit {
                    let from = word_left_offset(&edit.buffer, edit.buffer.len());
                    if edit.sel.is_some() || from < edit.buffer.len() {
                        edit.history.record(
                            &edit.buffer,
                            edit.buffer.len(),
                            edit.sel.map(|(s, _)| s),
                            FieldEditKind::Delete,
                        );
                        if !take_range_selection(&mut edit.buffer, &mut edit.sel) {
                            edit.buffer.truncate(from);
                        }
                    }
                }
                self.bump_meta_versions();
            } else if matches!(logical_key, Key::Named(NamedKey::Delete)) {
                if let Some(edit) = &mut self.meta_edit
                    && edit.sel.is_some()
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    take_range_selection(&mut edit.buffer, &mut edit.sel);
                    self.bump_meta_versions();
                }
            } else if let Key::Character(s) = &logical_key {
                let shift = self.modifiers.shift_key();
                match s.to_lowercase().as_str() {
                    "v" => {
                        let text = single_line(&self.clipboard_text());
                        if !text.is_empty()
                            && let Some(edit) = &mut self.meta_edit
                        {
                            append_field_insert(
                                &mut edit.buffer,
                                &mut edit.sel,
                                &mut edit.history,
                                &text,
                            );
                            self.bump_meta_versions();
                        }
                    }
                    "c" => {
                        let text = self
                            .meta_edit
                            .as_ref()
                            .map(|e| range_selection_text(&e.buffer, e.sel))
                            .unwrap_or_default();
                        if !text.is_empty() {
                            self.set_clipboard_text(&text);
                        }
                    }
                    "x" => {
                        let text = self
                            .meta_edit
                            .as_ref()
                            .map(|e| range_selection_text(&e.buffer, e.sel))
                            .unwrap_or_default();
                        if !text.is_empty() {
                            self.set_clipboard_text(&text);
                            if let Some(edit) = &mut self.meta_edit {
                                edit.history.record(
                                    &edit.buffer,
                                    edit.buffer.len(),
                                    edit.sel.map(|(st, _)| st),
                                    FieldEditKind::Delete,
                                );
                                take_range_selection(&mut edit.buffer, &mut edit.sel);
                                self.bump_meta_versions();
                            }
                        }
                    }
                    _ => {
                let mut changed = false;
                if let Some(edit) = &mut self.meta_edit {
                    match s.to_lowercase().as_str() {
                        "a" => {
                            edit.sel = Some((0, edit.buffer.len()));
                            edit.history.break_coalescing();
                            changed = true;
                        }
                        "z" | "y" => {
                            let mut caret = edit.buffer.len();
                            let mut anchor = edit.sel.map(|(st, _)| st);
                            changed = if s.eq_ignore_ascii_case("z") && !shift {
                                edit.history.undo(&mut edit.buffer, &mut caret, &mut anchor)
                            } else {
                                edit.history.redo(&mut edit.buffer, &mut caret, &mut anchor)
                            };
                            edit.sel = anchor.map(|st| (st.min(edit.buffer.len()), edit.buffer.len()));
                        }
                        _ => {}
                    }
                }
                if changed {
                    self.bump_meta_versions();
                }
                    }
                }
            }
            return;
        }
        match logical_key {
            Key::Named(NamedKey::Enter) => {
                if let Some(edit) = self.meta_edit.clone() {
                    self.commit_meta_edit(edit.key.clone(), &edit.buffer);
                }
                if let Some(edit) = &mut self.meta_edit {
                    edit.alpha_spring.retarget(0.0);
                }
            }
            Key::Named(NamedKey::Escape) => {
                if let Some(edit) = &mut self.meta_edit {
                    edit.alpha_spring.retarget(0.0);
                }
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(edit) = &mut self.meta_edit
                    && (edit.sel.is_some() || !edit.buffer.is_empty())
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    if !take_range_selection(&mut edit.buffer, &mut edit.sel) {
                        let from = prev_char_boundary(&edit.buffer, edit.buffer.len());
                        edit.buffer.truncate(from);
                    }
                }
                self.bump_meta_versions();
            }
            // Space arrives as NamedKey::Space, not Character.
            Key::Named(NamedKey::Space) => {
                if let Some(edit) = &mut self.meta_edit {
                    append_field_insert(&mut edit.buffer, &mut edit.sel, &mut edit.history, " ");
                }
                self.bump_meta_versions();
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(edit) = &mut self.meta_edit
                    && edit.sel.is_some()
                {
                    edit.history.record(
                        &edit.buffer,
                        edit.buffer.len(),
                        edit.sel.map(|(s, _)| s),
                        FieldEditKind::Delete,
                    );
                    take_range_selection(&mut edit.buffer, &mut edit.sel);
                    self.bump_meta_versions();
                }
            }
            Key::Character(s) => {
                if let Some(edit) = &mut self.meta_edit {
                    let text: String = s.chars().filter(|c| !c.is_control()).collect();
                    if !text.is_empty() {
                        append_field_insert(&mut edit.buffer, &mut edit.sel, &mut edit.history, &text);
                    }
                }
                self.bump_meta_versions();
            }
            _ => {}
        }
    }

    /// Inspector/sidebar rows re-read the in-progress meta buffer;
    /// bump all three versions after any meta-edit keystroke.
    pub(crate) fn bump_meta_versions(&mut self) {
        self.inspector_version += 1;
        self.sidebar_version += 1;
        self.right_version += 1;
    }

    pub(crate) fn commit_meta_edit(&mut self, key: String, buffer: &str) {
        let Some(page_id) = self.page_id.clone() else {
            return;
        };
        let buffer = buffer.trim();
        if key.is_empty() {
            // Add-new buffer is `key=value`.
            if let Some((k, v)) = buffer.split_once('=') {
                let (k, v) = (k.trim(), v.trim());
                if !k.is_empty()
                    && let Some(storage) = &mut self.storage
                {
                    if k.eq_ignore_ascii_case("tags") {
                        let tags: Vec<String> = v
                            .split(',')
                            .map(|t| t.trim().to_owned())
                            .filter(|t| !t.is_empty())
                            .collect();
                        let _ = storage.set_page_tags(&page_id, &tags);
                    } else {
                        let value = parse_meta_value(v);
                        let _ = storage.set_page_meta(&page_id, k, &value);
                    }
                }
            }
        } else if key == "tags" {
            let tags: Vec<String> = buffer
                .split(',')
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect();
            if let Some(storage) = &mut self.storage {
                let _ = storage.set_page_tags(&page_id, &tags);
            }
        } else if buffer.is_empty() {
            if let Some(storage) = &mut self.storage {
                let _ = storage.delete_page_meta(&page_id, &key);
            }
        } else if let Some(storage) = &mut self.storage {
            let value = parse_meta_value(buffer);
            let _ = storage.set_page_meta(&page_id, &key, &value);
        }
        self.refresh_inspector();
    }
}

/// Sanitizes a page title into a safe `.templ` file stem: a
/// single path component with separators/control chars blanked,
/// trimmed (including trailing dots/spaces), capped at 80 chars.
/// `None` when nothing usable remains.
/// Autosave form of a title buffer: trimmed, and a blank title
/// saves as "Untitled" (page titles are never empty in the DB).
fn effective_title_name(buffer: &str) -> String {
    let trimmed = buffer.trim();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed.to_owned()
    }
}

fn title_file_stem(title: &str) -> Option<String> {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stem = cleaned.trim().trim_end_matches(['.', ' ']).trim();
    if stem.is_empty() || stem == "." || stem == ".." {
        return None;
    }
    let capped: String = stem.chars().take(80).collect();
    let capped = capped.trim_end_matches(['.', ' ']).trim();
    if capped.is_empty() {
        None
    } else {
        Some(capped.to_owned())
    }
}

/// First free `<stem>.templ` path in `dir` (`<stem> 2.templ`, … on
/// collision, considering `-wal`/`-shm` sidecars as taken too).
/// Returns `current` itself when it already matches the stem.
pub(crate) fn unique_templ_path(dir: &Path, stem: &str, current: &Path) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}.templ"));
    if candidate == current {
        return candidate;
    }
    let mut n = 2u32;
    loop {
        let taken = candidate.symlink_metadata().is_ok()
            || PathBuf::from(format!("{}-wal", candidate.to_string_lossy()))
                .symlink_metadata()
                .is_ok()
            || PathBuf::from(format!("{}-shm", candidate.to_string_lossy()))
                .symlink_metadata()
                .is_ok();
        if !taken {
            return candidate;
        }
        candidate = dir.join(format!("{stem} {n}.templ"));
        n += 1;
    }
}

/// Property values typed in the inspector: JSON scalars parse as
/// JSON, everything else is a plain string.
fn parse_meta_value(text: &str) -> serde_json::Value {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
        && !matches!(
            v,
            serde_json::Value::Array(_) | serde_json::Value::Object(_)
        )
    {
        return v;
    }
    serde_json::Value::String(text.to_owned())
}

#[cfg(test)]
mod rename_file_tests {
    use super::{effective_title_name, title_file_stem, unique_templ_path};
    use std::path::PathBuf;

    #[test]
    fn stem_sanitizes() {
        assert_eq!(title_file_stem("Research Notes").as_deref(), Some("Research Notes"));
        assert_eq!(title_file_stem("2026-12-13").as_deref(), Some("2026-12-13"));
        assert_eq!(title_file_stem("a/b\\c").as_deref(), Some("a b c"));
        assert_eq!(title_file_stem("  padded  ").as_deref(), Some("padded"));
        assert_eq!(title_file_stem("name...").as_deref(), Some("name"));
        assert_eq!(title_file_stem("..."), None);
        assert_eq!(title_file_stem(".."), None);
        assert_eq!(title_file_stem("   "), None);
        assert_eq!(title_file_stem(""), None);
        assert_eq!(title_file_stem("a\tb").as_deref(), Some("a b"));
        let long = "x".repeat(100);
        assert_eq!(title_file_stem(&long).map(|s| s.len()), Some(80));
    }

    #[test]
    fn effective_title_name_trims_and_falls_back() {
        assert_eq!(effective_title_name("Research Notes"), "Research Notes");
        assert_eq!(effective_title_name("  padded  "), "padded");
        assert_eq!(effective_title_name(""), "Untitled");
        assert_eq!(effective_title_name("   "), "Untitled");
        // Slashes stay legal in the DB title (the filename stem
        // sanitizes them at file-sync time).
        assert_eq!(effective_title_name("a/b"), "a/b");
        assert_eq!(title_file_stem(&effective_title_name("a/b")).as_deref(), Some("a b"));
        assert_eq!(title_file_stem(&effective_title_name("")).as_deref(), Some("Untitled"));
    }

    #[test]
    fn unique_path_suffixes_on_collision() {
        let dir = std::env::temp_dir();
        let stem = format!("templnote-stem-test-{}", std::process::id());
        let current = dir.join("current.templ");
        let first = unique_templ_path(&dir, &stem, &current);
        assert_eq!(first, dir.join(format!("{stem}.templ")));
        // Occupy the first candidate (and a sidecar-only twin).
        std::fs::write(&first, b"x").unwrap();
        let second = unique_templ_path(&dir, &stem, &current);
        assert_eq!(second, dir.join(format!("{stem} 2.templ")));
        std::fs::write(
            PathBuf::from(format!("{}-wal", second.to_string_lossy())),
            b"x",
        )
        .unwrap();
        let third = unique_templ_path(&dir, &stem, &current);
        assert_eq!(third, dir.join(format!("{stem} 3.templ")));
        // Already-current path returns itself unchanged.
        assert_eq!(unique_templ_path(&dir, &stem, &first), first);
        std::fs::remove_file(&first).ok();
        std::fs::remove_file(PathBuf::from(format!("{}-wal", second.to_string_lossy()))).ok();
    }
}

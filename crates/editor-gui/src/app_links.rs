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

    pub(crate) fn resolve_wiki_title(&self, title: &str) -> Option<WikiCandidate> {
        let needle = title.trim().to_lowercase();
        self.wiki_candidates("", usize::MAX)
            .into_iter()
            .find(|c| c.title.trim().to_lowercase() == needle)
    }

    /// Opens the `[[` popup when the caret just typed `[[`, or
    /// refreshes/closes it as the query text changes under it.
    /// Called after every text insertion/deletion in the editor.
    pub(crate) fn sync_link_popup(&mut self) {
        let cursor = self.doc.cursor();
        if self.link_popup.is_some() {
            let (block_index, query_start) = {
                let state = self.link_popup.as_ref().unwrap();
                (state.block_index, state.query_start)
            };
            if state_is_closing(self) {
                return;
            }
            let valid = cursor.block_index == block_index
                && cursor.byte_offset >= query_start + 2
                && self.doc.blocks().get(block_index).is_some();
            if !valid {
                self.close_link_popup();
                return;
            }
            let text = self.doc.blocks()[block_index].plain_text();
            let typed = &text[query_start..cursor.byte_offset.min(text.len())];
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
                    self.link_version_counter += 1;
                    state.version = self.link_version_counter;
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
        let block = &self.doc.blocks()[cursor.block_index];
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
        let upto = &text[..cursor.byte_offset.min(text.len())];
        if !upto.ends_with("[[") {
            return;
        }
        self.link_version_counter += 1;
        let version = self.link_version_counter;
        self.link_popup = Some(LinkPopupState {
            block_index: cursor.block_index,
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
        let block_index = self.doc.cursor().block_index;
        let mut span = editor_core::InlineSpan::new(candidate.title.clone());
        span.link = Some(LinkTarget::Page(candidate.page_id.clone()).href());
        self.doc
            .replace_block_range_with_span(block_index, query_start, query_end, span);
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
                        self.link_version_counter += 1;
                        state.version = self.link_version_counter;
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
                        self.link_version_counter += 1;
                        state.version = self.link_version_counter;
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
                        self.link_version_counter += 1;
                        state.version = self.link_version_counter;
                        state.start = center_window_start(state.selected, len, 8);
                    }
                }
                true
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(state) = &mut self.link_popup {
                    state.selected = state.selected.saturating_sub(8);
                    self.link_version_counter += 1;
                    state.version = self.link_version_counter;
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
        let block_index = self.doc.cursor().block_index;
        self.doc.convert_inline_math_in_block(block_index);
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
        if current.as_deref() != Some(file.as_path()) && !file.as_os_str().is_empty()
            && !self.open_storage_at(file) {
                return false;
            }
        if !self.switch_to_page(page_id) {
            return false;
        }
        if let Some(block_id) = block_id
            && let Some(idx) = self.doc.blocks().iter().position(|b| b.id == block_id)
        {
            self.doc.place_cursor(
                Cursor {
                    block_index: idx,
                    byte_offset: 0,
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
                    Cursor {
                        block_index: idx,
                        byte_offset: 0,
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

    fn link_preview_content_uncached(&self, href: &str) -> (Vec<String>, bool) {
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
                } else {
                    Workspace::open(&file)
                        .ok()
                        .and_then(|ws| ws.get_page(&page_id).ok().flatten())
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
        self.link_version_counter += 1;
        self.link_preview = Some(LinkPreviewState {
            href,
            x,
            y: y + h,
            lines,
            broken,
            version: self.link_version_counter,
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
        let Some(page_id) = self.page_id.clone() else {
            self.page_meta.clear();
            self.page_tags.clear();
            self.page_flags = (false, false);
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
        self.inspector_version += 1;
        self.sidebar_version += 1;
        self.right_version += 1;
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
            self.inspector_version += 1;
            self.sidebar_version += 1;
            self.right_version += 1;
            return;
        }
        if node_id == "meta:archived" {
            let next = !self.page_flags.1;
            if let Some(storage) = &mut self.storage {
                let _ = storage.set_page_archived(&page_id, next);
            }
            self.page_flags.1 = next;
            self.inspector_version += 1;
            self.sidebar_version += 1;
            self.right_version += 1;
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
        self.meta_edit = Some(MetaEditState {
            key: key.to_owned(),
            buffer,
            alpha_spring: Spring::popup_in(),
        });
        self.inspector_version += 1;
        self.sidebar_version += 1;
        self.right_version += 1;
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
                if let Some(edit) = &mut self.meta_edit {
                    edit.buffer.pop();
                }
                self.inspector_version += 1;
                self.sidebar_version += 1;
                self.right_version += 1;
            }
            Key::Character(s) => {
                if let Some(edit) = &mut self.meta_edit {
                    for ch in s.chars().filter(|c| !c.is_control()) {
                        edit.buffer.push(ch);
                    }
                }
                self.inspector_version += 1;
                self.sidebar_version += 1;
                self.right_version += 1;
            }
            _ => {}
        }
    }

    fn commit_meta_edit(&mut self, key: String, buffer: &str) {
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

fn state_is_closing(app: &App) -> bool {
    app.link_popup.as_ref().is_some_and(|s| s.closing)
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

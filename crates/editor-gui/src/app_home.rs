//! Home screen shown when no document is open: a drawn logo, quick
//! actions, favorites and recently edited documents from the library
//! index.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use templnote_storage::{GlobalHitKind, Workspace};
use winit::keyboard::{Key, NamedKey};

use crate::{App, HomeDocView, HomeHit, HomeView};

const HOME_MAX_FAVORITES: usize = 3;
const HOME_MAX_RECENTS: usize = 3;

#[derive(Clone)]
pub(crate) struct HomeEntry {
    pub(crate) file_path: PathBuf,
    pub(crate) page_id: String,
    pub(crate) title: String,
    pub(crate) context: String,
    pub(crate) favorite: bool,
}

impl App {
    /// Rebuilds the home screen's document lists directly from the
    /// live workspace database when open (instant, never stale),
    /// falling back to the library index otherwise.
    pub(crate) fn refresh_home_entries(&mut self) {
        if let Some(storage) = &self.storage {
            let db_path = storage.db_path().to_path_buf();
            let mut pages = storage.list_pages().unwrap_or_default();
            pages.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            let mut favorites = Vec::new();
            let mut recents = Vec::new();
            for page in pages {
                if page.archived {
                    continue;
                }
                let entry = HomeEntry {
                    file_path: db_path.clone(),
                    page_id: page.id,
                    title: if page.title.trim().is_empty() {
                        "Untitled".to_owned()
                    } else {
                        page.title
                    },
                    context: String::new(),
                    favorite: page.favorite,
                };
                if entry.favorite {
                    if favorites.len() < HOME_MAX_FAVORITES {
                        favorites.push(entry);
                    }
                } else if recents.len() < HOME_MAX_RECENTS {
                    recents.push(entry);
                }
                if favorites.len() >= HOME_MAX_FAVORITES && recents.len() >= HOME_MAX_RECENTS {
                    break;
                }
            }
            self.home_favorites = favorites;
            self.home_recents = recents;
            let count = self.home_favorites.len() + self.home_recents.len();
            self.home_selected = self.home_selected.min(count.saturating_sub(1));
            self.home_version = self.home_version.wrapping_add(1);
            return;
        }
        let Some(index) = &self.index else {
            self.home_favorites.clear();
            self.home_recents.clear();
            self.home_selected = 0;
            self.home_version = self.home_version.wrapping_add(1);
            return;
        };
        let hits = index
            .search_global("", (HOME_MAX_FAVORITES + HOME_MAX_RECENTS + 8).min(100))
            .unwrap_or_default();
        let rel_display = |path: &str| -> String {
            let p = std::path::Path::new(path);
            if let Some(lib) = &self.library_dir
                && let Ok(rest) = p.strip_prefix(lib)
            {
                let parent = rest.parent().unwrap_or(std::path::Path::new(""));
                return parent.to_string_lossy().into_owned();
            }
            String::new()
        };
        let mut favorites = Vec::new();
        let mut recents = Vec::new();
        for hit in hits {
            if hit.kind != GlobalHitKind::Page {
                continue;
            }
            let entry = HomeEntry {
                file_path: PathBuf::from(&hit.file_path),
                page_id: hit.page_id,
                title: if hit.title.trim().is_empty() {
                    "Untitled".to_owned()
                } else {
                    hit.title
                },
                context: rel_display(&hit.file_path),
                favorite: hit.favorite,
            };
            if entry.favorite {
                if favorites.len() < HOME_MAX_FAVORITES {
                    favorites.push(entry);
                }
            } else if recents.len() < HOME_MAX_RECENTS {
                recents.push(entry);
            }
            if favorites.len() >= HOME_MAX_FAVORITES && recents.len() >= HOME_MAX_RECENTS {
                break;
            }
        }
        self.home_favorites = favorites;
        self.home_recents = recents;
        let count = self.home_favorites.len() + self.home_recents.len();
        self.home_selected = self.home_selected.min(count.saturating_sub(1));
        self.home_version = self.home_version.wrapping_add(1);
    }

    pub(crate) fn home_entry(&self, idx: usize) -> Option<&HomeEntry> {
        self.home_favorites
            .iter()
            .chain(self.home_recents.iter())
            .nth(idx)
    }

    pub(crate) fn home_view(&mut self) -> Option<HomeView> {
        if !self.home_open {
            return None;
        }
        // Settings takes over the active pane while it is open.
        if self.settings_open || self.settings_pane.is_some() {
            return None;
        }
        let doc_count = self.home_favorites.len() + self.home_recents.len();
        let mut hover_p = Vec::with_capacity(1 + doc_count);
        let mut version =
            self.home_version ^ ((self.home_selected as u64) << 24) ^ ((doc_count as u64) << 40);
        for hit in [HomeHit::New]
            .into_iter()
            .chain((0..doc_count).map(HomeHit::Doc))
        {
            let p = self
                .home_hover_anims
                .get(&hit)
                .map_or(0.0, |s| s.value.clamp(0.0, 1.0));
            hover_p.push(p);
            version ^= ((p * 512.0).round() as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .rotate_left((hit_index(&hit) as u32) % 63);
        }
        Some(HomeView {
            favorites: self
                .home_favorites
                .iter()
                .map(|e| HomeDocView {
                    title: e.title.clone(),
                    context: e.context.clone(),
                    favorite: e.favorite,
                })
                .collect(),
            recents: self
                .home_recents
                .iter()
                .map(|e| HomeDocView {
                    title: e.title.clone(),
                    context: e.context.clone(),
                    favorite: e.favorite,
                })
                .collect(),
            selected: self.home_selected,
            hover_p,
            version,
        })
    }

    /// Flushes any pending edits, closes all document state and
    /// transitions to the home screen. Never creates a document.
    pub(crate) fn enter_home(&mut self) {
        if self.page_id.is_some() && self.has_unsaved_page_changes() {
            self.sync_storage(true);
        }
        if self.title_edit.is_some() {
            self.commit_title_edit();
        }
        self.flush_cover_persist();
        self.remember_page_view();
        if let Some(stop) = self.watcher_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.watcher_thread = None;
        self.watched_db_path = None;
        self.refresh_home_entries();
        self.storage = None;
        self.page_id = None;
        if !self.home_open && self.saved_panels.is_none() {
            self.saved_panels = Some((self.left_panel.open, self.right_panel.open));
        }
        self.home_open = true;
        self.settings_open = false;
        self.settings_pane = None;
        self.settings_alpha_spring = None;
        self.settings_y_spring = None;
        self.dragging_blur = false;
        self.font_dropdown = None;
        self.left_panel.open = false;
        self.right_panel.open = false;
        self.doc = editor_core::Document::new();
        self.doc_vim.reset_transient();
        self.doc_vim.set_mode(crate::vim::VimMode::Normal);
        self.vim_visual = None;
        self.page_title.clear();
        self.page_revision = 0;
        self.saved_doc_revision = self.doc.revision();
        self.last_seen_doc_revision = self.doc.revision();
        self.reset_saved_blocks();
        self.save_deadline = None;
        self.title_persist_deadline = None;
        self.title_file_dirty = false;
        self.cover_persist_deadline = None;
        self.panes = crate::app_panes::PaneSet::new();
        self.panel_focus = crate::PanelFocus::Editor;
        self.title_edit = None;
        self.meta_edit = None;
        self.table_edit = None;
        self.table_focus = None;
        self.database_focused = false;
        self.sidebar_edit = None;
        self.link_popup = None;
        self.slash_menu = None;
        self.block_menu = None;
        self.link_preview = None;
        self.emoji_picker = None;
        self.switcher = None;
        self.cover_drag = None;
        self.column_resize = None;
        self.gutter_drag = None;
        self.marquee_drag = None;
        self.tree_drag = None;
        self.dragging = false;
        self.videos.clear();
        self.audio_player = None;
        self.audio_playing = None;
        self.history_back.clear();
        self.history_forward.clear();
        self.pending_history_prev = None;
        self.scroll_spring = None;
        self.home_selected = 0;
        self.home_hover_anims.clear();
        self.toolbar_version += 1;
        if let Some(renderer) = &mut self.renderer {
            renderer.set_scroll(0.0);
        }
        self.begin_view_transition();
        self.refresh_inspector();
        self.refresh_database_state();
        if let Some(window) = &self.window {
            window.set_title("templnote");
        }
        self.request_redraw();
    }

    /// Switches to the active document/editor view from Home or Settings.
    pub(crate) fn enter_editor(&mut self) {
        if self.settings_open {
            if self.home_open {
                // Close Settings and reopen the active/first buffer if one exists.
                self.settings_open = false;
                self.settings_pane = None;
                self.settings_alpha_spring = None;
                self.settings_y_spring = None;
                self.font_dropdown = None;
                if let Some(idx) = self.active_buffer.or_else(|| (!self.open_buffers.is_empty()).then_some(0)) {
                    let _ = self.switch_buffer(idx);
                } else {
                    self.begin_view_transition();
                }
            } else {
                self.close_settings();
            }
        } else if self.home_open {
            if let Some(idx) = self.active_buffer.or_else(|| (!self.open_buffers.is_empty()).then_some(0)) {
                let _ = self.switch_buffer(idx);
            } else if !self.home_favorites.is_empty() || !self.home_recents.is_empty() {
                let idx = self.home_selected.min(
                    (self.home_favorites.len() + self.home_recents.len()).saturating_sub(1),
                );
                self.open_home_entry(idx);
            }
        }
        self.request_redraw();
    }

    /// Opens the selected document from the home screen.
    pub(crate) fn open_home_entry(&mut self, idx: usize) {
        let Some(entry) = self.home_entry(idx).cloned() else {
            return;
        };
        if self.open_storage_at_page(entry.file_path, Some(&entry.page_id)) {
            self.library_dirty = true;
        }
    }

    /// Creates a fresh `Untitled[-N].templ` in the library root and
    /// opens it. Invoked only by an explicit user action.
    pub(crate) fn new_document_from_home(&mut self) {
        let Some(dir) = self.library_dir.clone() else {
            return;
        };
        let mut candidate = dir.join("Untitled.templ");
        let mut counter = 2u32;
        while candidate.exists() {
            candidate = dir.join(format!("Untitled-{counter}.templ"));
            counter += 1;
        }
        if self.open_storage_at(candidate) {
            self.rebuild_library_tree();
            self.library_dirty = true;
        }
    }

    pub(crate) fn activate_home_hit(&mut self, hit: HomeHit) {
        match hit {
            HomeHit::New => self.new_document_from_home(),
            HomeHit::Doc(idx) => {
                self.home_selected = idx;
                self.open_home_entry(idx);
            }
        }
        self.request_redraw();
    }

    pub(crate) fn handle_home_key(&mut self, logical_key: Key, command: bool, extend: bool) {
        if command {
            if let Key::Character(s) = &logical_key {
                match s.to_lowercase().as_str() {
                    "p" => self.open_switcher(),
                    "n" => self.new_document_from_home(),
                    "o" => self.open_file_dialog(),
                    "+" | "=" => {
                        let zoom = self.zoom_up();
                        self.apply_zoom(zoom);
                    }
                    "-" | "_" => {
                        let zoom = self.zoom_down();
                        self.apply_zoom(zoom);
                    }
                    "0" => self.apply_zoom(1.0),
                    _ => {}
                }
            }
            return;
        }
        let count = self.home_favorites.len() + self.home_recents.len();
        match logical_key {
            Key::Named(NamedKey::ArrowDown) => {
                if count > 0 {
                    self.home_selected = (self.home_selected + 1) % count;
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if count > 0 {
                    self.home_selected = (self.home_selected + count - 1) % count;
                }
            }
            Key::Named(NamedKey::Enter) => {
                self.open_home_entry(self.home_selected);
            }
            Key::Character(s) => match s.to_ascii_lowercase().as_str() {
                "j" => {
                    if count > 0 {
                        self.home_selected = (self.home_selected + 1) % count;
                    }
                }
                "k" => {
                    if count > 0 {
                        self.home_selected = (self.home_selected + count - 1) % count;
                    }
                }
                "n" => self.new_document_from_home(),
                "s" => self.toggle_settings(),
                "/" => self.open_switcher(),
                _ => {}
            },
            _ => {}
        }
        let _ = extend;
        self.request_redraw();
    }
}

fn hit_index(hit: &HomeHit) -> usize {
    match hit {
        HomeHit::New => 0,
        HomeHit::Doc(i) => 1 + *i,
    }
}

/// Picks the most recently updated root page of an existing workspace
/// without creating one. Used at startup and after deleting the last
/// open document.
pub(crate) fn preferred_existing_page(storage: &Workspace) -> Option<String> {
    let pages = storage.list_pages().ok()?;
    pages
        .iter()
        .find(|page| page.parent_id.is_none() && !page.archived)
        .or_else(|| pages.iter().find(|page| page.parent_id.is_none()))
        .or_else(|| pages.first())
        .map(|page| page.id.clone())
}

//! Session-only `.templ` document buffers and the bottom bufferline.

use std::path::PathBuf;

use winit::keyboard::Key;

use crate::{App, renderer::BufferTabView};

pub(crate) struct OpenBuffer {
    pub(crate) file: PathBuf,
    pub(crate) page_id: String,
    pub(crate) title: String,
}

impl App {
    fn normalized_buffer_path(path: PathBuf) -> PathBuf {
        std::fs::canonicalize(&path).unwrap_or(path)
    }

    pub(crate) fn active_buffer_index(&self) -> Option<usize> {
        self.storage.as_ref()?;
        self.active_buffer
            .filter(|index| *index < self.open_buffers.len())
    }

    /// Resolves the active tab from the live workspace when a
    /// user-triggered action needs a definitive buffer identity.
    /// The cached index remains the fast path for status rendering.
    pub(crate) fn current_buffer_index(&self) -> Option<usize> {
        let path = self
            .storage
            .as_ref()
            .map(|storage| Self::normalized_buffer_path(storage.db_path().to_path_buf()))?;
        let page_id = self.page_id.as_deref();
        self.open_buffers
            .iter()
            .position(|buffer| {
                buffer.file == path && page_id.is_none_or(|id| buffer.page_id == id)
            })
            .or_else(|| self.active_buffer_index())
    }

    /// Adds or refreshes the current page buffer.
    pub(crate) fn track_active_buffer(&mut self) {
        let (Some(storage), Some(page_id)) = (&self.storage, &self.page_id) else {
            return;
        };
        let file = Self::normalized_buffer_path(storage.db_path().to_path_buf());
        let page_id = page_id.clone();
        let title = if !self.page_title.trim().is_empty() {
            self.page_title.clone()
        } else {
            storage
                .get_page(&page_id)
                .ok()
                .flatten()
                .map(|p| p.title)
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Untitled".to_owned())
        };
        let idx = if let Some(idx) = self
            .open_buffers
            .iter()
            .position(|buffer| buffer.file == file && buffer.page_id == page_id)
        {
            self.open_buffers[idx].title = title;
            idx
        } else {
            self.open_buffers.push(OpenBuffer {
                file,
                page_id,
                title,
            });
            self.open_buffers.len() - 1
        };
        self.active_buffer = Some(idx);
        let visible = self.visible_buffer_count();
        if idx < self.buffer_start {
            self.buffer_start = idx;
        } else if idx >= self.buffer_start + visible {
            self.buffer_start = idx + 1 - visible;
        }
    }

    fn visible_buffer_count(&self) -> usize {
        // Reserve the mode label, overflow arrows, zoom and settings.
        ((self.logical_window_width() - 230.0).max(120.0) / 120.0)
            .floor()
            .max(1.0) as usize
    }

    pub(crate) fn buffer_status_view(&mut self) -> (Vec<BufferTabView>, Option<usize>, usize) {
        let active = self.active_buffer_index();
        let visible = self.visible_buffer_count();
        if let Some(active) = active {
            if active < self.buffer_start {
                self.buffer_start = active;
            } else if active >= self.buffer_start + visible {
                self.buffer_start = active + 1 - visible;
            }
        }
        let max_start = self.open_buffers.len().saturating_sub(visible);
        self.buffer_start = self.buffer_start.min(max_start);
        (
            self.open_buffers
                .iter()
                .map(|buffer| BufferTabView {
                    title: buffer.title.clone(),
                })
                .collect(),
            active,
            self.buffer_start,
        )
    }

    pub(crate) fn switch_buffer(&mut self, index: usize) -> bool {
        let Some(buffer) = self.open_buffers.get(index) else {
            return false;
        };
        let file = buffer.file.clone();
        let page_id = buffer.page_id.clone();
        if self.current_buffer_index() == Some(index) {
            return true;
        }
        let switched = self.open_storage_at_page(file, Some(&page_id));
        if switched {
            self.track_active_buffer();
            self.request_redraw();
        }
        switched
    }

    pub(crate) fn cycle_buffer(&mut self, forward: bool) {
        if self.open_buffers.len() < 2 {
            return;
        }
        let current = self.current_buffer_index().unwrap_or(0);
        let next = if forward {
            (current + 1) % self.open_buffers.len()
        } else {
            (current + self.open_buffers.len() - 1) % self.open_buffers.len()
        };
        self.switch_buffer(next);
    }

    pub(crate) fn close_buffer(&mut self, index: usize) -> bool {
        if index >= self.open_buffers.len() {
            return false;
        }
        // Resolve the current document from the live workspace for
        // close actions. The cached index can be stale after external
        // file rename/delete or a failed workspace transition; treating
        // that as an inactive tab removes its label but leaves the page
        // open, which makes the close button appear broken.
        let active = self.current_buffer_index();
        if active == Some(index) && self.open_buffers.len() == 1 {
            // Force pending writes before closing the last buffer into home.
            if self.title_edit.is_some() {
                self.commit_title_edit();
            }
            self.flush_cover_persist();
            if !self.save_all_open_panes() {
                eprintln!("Refusing to close last buffer: failed to save open panes");
                return false;
            }
        }

        if active == Some(index) {
            if self.open_buffers.len() == 1 {
                self.open_buffers.remove(index);
                self.active_buffer = None;
                self.enter_home();
                return true;
            }

            // Open the replacement before removing the current entry.
            // If it cannot be loaded, leave the still-open document
            // and bufferline untouched.
            let next = if index + 1 < self.open_buffers.len() {
                index + 1
            } else {
                index - 1
            };
            if !self.switch_buffer(next) {
                return false;
            }
            self.open_buffers.remove(index);
            self.active_buffer = self.current_buffer_index();
        } else {
            self.open_buffers.remove(index);
            self.active_buffer = active.map(|current| {
                if current > index {
                    current - 1
                } else {
                    current
                }
            });
        }
        // The empty-buffer invariant is stronger than the cached
        // active index: if the last tab was removed for any reason,
        // never leave a document visible without a buffer entry.
        if self.open_buffers.is_empty() {
            self.active_buffer = None;
            self.enter_home();
            return true;
        }
        if self.buffer_start > index {
            self.buffer_start -= 1;
        }
        self.request_redraw();
        true
    }

    pub(crate) fn handle_buffer_hit(&mut self, hit: crate::BufferHit) {
        match hit {
            crate::BufferHit::Select(index) => {
                self.switch_buffer(index);
            }
            crate::BufferHit::Close(index) => {
                self.close_buffer(index);
            }
            crate::BufferHit::ScrollBack => {
                let visible = self.visible_buffer_count();
                self.buffer_start = self.buffer_start.saturating_sub(visible);
                self.request_redraw();
            }
            crate::BufferHit::ScrollForward => {
                let visible = self.visible_buffer_count();
                let max_start = self.open_buffers.len().saturating_sub(visible);
                self.buffer_start = (self.buffer_start + visible).min(max_start);
                self.request_redraw();
            }
        }
    }

    pub(crate) fn buffer_alt_key(&mut self, key: &Key) -> bool {
        let Key::Character(s) = key else {
            return false;
        };
        let Some(digit) = s.chars().next().and_then(|c| c.to_digit(10)) else {
            return false;
        };
        if digit == 0 {
            return false;
        }
        self.switch_buffer((digit as usize) - 1)
    }
}

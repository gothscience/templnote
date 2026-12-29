//! Split-tree primitives used by the editor's pane host.
//!
//! This module deliberately keeps layout independent from `App` and
//! the renderer so pane topology and resizing can be tested without a
//! window or GPU.

use std::collections::HashMap;

use editor_core::{Cursor, Document};

use crate::{app_vim::VimVisualState, vim::VimEngine};

const MIN_PANE_EXTENT: f32 = 240.0;
const DIVIDER_HIT_HALF: f32 = 6.0;

/// Stable identity of a divider inside the split tree, so a drag keeps
/// targeting the same boundary even after it moves away from the press
/// point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DividerRef {
    /// Child indices from the root split down to the split owning the
    /// boundary; empty means the root split.
    path: Vec<usize>,
    /// Trailing boundary of this child within its parent split.
    boundary: usize,
}

/// Divider captured on press, including the pointer's offset from the
/// boundary along the divider's axis.
#[derive(Debug, Clone)]
pub(crate) struct DividerHit {
    pub(crate) divider: DividerRef,
    pub(crate) grab_offset: f32,
    pub(crate) orientation: SplitOrientation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PaneId(pub(crate) u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SplitOrientation {
    /// Children are laid out from left to right.
    Vertical,
    /// Children are laid out from top to bottom.
    Horizontal,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SplitNode {
    Leaf(PaneId),
    Split {
        orientation: SplitOrientation,
        children: Vec<SplitNode>,
        /// Relative child sizes. Kept positive and normalized by layout.
        weights: Vec<f32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaneRect {
    pub id: PaneId,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Inactive pane snapshot. The active document continues to use `App`'s
/// existing fields so the editor, storage and renderer remain the source of
/// truth for the focused pane.
pub(crate) struct PaneState {
    pub doc: Document,
    pub saved_doc_revision: u64,
    pub vim: VimEngine,
    pub visual: Option<VimVisualState>,
    pub last_find: Option<(char, bool, bool)>,
    pub cursor: Cursor,
    pub scroll: f32,
    pub file: Option<std::path::PathBuf>,
    pub page_id: Option<String>,
    pub title: String,
    pub tags: Vec<String>,
    pub cover_id: Option<String>,
    pub cover_trim: Option<[f32; 4]>,
    pub cover_focal_x: f32,
    pub cover_focal_y: f32,
    pub cover_zoom: f32,
    pub cover_anim: f32,
    pub caret_after: bool,
    pub source_blocks: std::collections::HashSet<String>,
}

/// Shared, live state for one page; mirrored into every pane that
/// resolves to the same `(file, page_id)`.
struct SharedPageState<'a> {
    doc: &'a Document,
    vim: &'a VimEngine,
    title: &'a str,
    tags: &'a [String],
    cover_id: Option<&'a str>,
    cover_trim: Option<[f32; 4]>,
    cover_focal_x: f32,
    cover_focal_y: f32,
    cover_zoom: f32,
    cover_anim: f32,
    source_blocks: &'a std::collections::HashSet<String>,
}

fn merge_shared_page_state(state: &mut PaneState, shared: &SharedPageState<'_>) {
    // Document::clone carries both undo and redo stacks, so cloning
    // only when the revision changes gives every pane the same shared
    // history without cloning on idle frames.
    if state.doc.revision() != shared.doc.revision() {
        let cursor = state.cursor;
        state.doc = shared.doc.clone();
        state.doc.place_cursor(cursor, false);
    }
    state.doc.clear_selection();
    state.doc.clear_block_selection();
    state.vim = shared.vim.clone();
    state.visual = None;
    state.title = shared.title.to_owned();
    state.tags = shared.tags.to_vec();
    state.cover_id = shared.cover_id.map(str::to_owned);
    state.cover_trim = shared.cover_trim;
    state.cover_focal_x = shared.cover_focal_x;
    state.cover_focal_y = shared.cover_focal_y;
    state.cover_zoom = shared.cover_zoom;
    state.cover_anim = shared.cover_anim;
    state.source_blocks = shared.source_blocks.clone();
}

pub(crate) struct PaneSet {
    pub tree: SplitNode,
    pub active: PaneId,
    pub inactive: HashMap<PaneId, PaneState>,
    next_id: u64,
}

impl PaneSet {
    pub(crate) fn new() -> Self {
        Self {
            tree: SplitNode::Leaf(PaneId(1)),
            active: PaneId(1),
            inactive: HashMap::new(),
            next_id: 2,
        }
    }

    pub(crate) fn split_active(&mut self, orientation: SplitOrientation) -> PaneId {
        let id = PaneId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(2);
        assert!(self.tree.split(self.active, id, orientation));
        id
    }

    pub(crate) fn close_active(&mut self) -> bool {
        if self.tree.close(self.active) {
            self.inactive.remove(&self.active);
            let rects = self.tree.layout(0.0, 0.0, 1.0, 1.0);
            self.active = rects.first().expect("a split tree has a leaf").id;
            true
        } else {
            false
        }
    }
}

impl super::App {
    pub(crate) fn pane_work_rect(&self) -> (f32, f32, f32, f32) {
        let gap = super::renderer::CARD_GAP;
        let left = if self.left_panel.open {
            self.effective_panel_width(super::PanelSide::Left) + gap
        } else {
            gap
        };
        let right = if self.right_panel.open {
            self.effective_panel_width(super::PanelSide::Right) + gap
        } else {
            gap
        };
        (
            left,
            super::renderer::TOOLBAR_H,
            (self.logical_window_width() - left - right).max(0.0),
            (self.logical_window_height() - super::renderer::TOOLBAR_H - super::renderer::STATUS_H)
                .max(0.0),
        )
    }

    /// Captures the divider under `(x, y)` for a continuous drag.
    pub(crate) fn pane_divider_hit(&self, x: f32, y: f32) -> Option<DividerHit> {
        let (rx, ry, w, h) = self.pane_work_rect();
        self.panes.tree.divider_at(x, y, rx, ry, w, h)
    }

    pub(crate) fn pane_divider_drag_to(&mut self, x: f32, y: f32) {
        let Some(drag) = self.pane_divider_drag.as_ref() else {
            return;
        };
        let (rx, ry, w, h) = self.pane_work_rect();
        self.panes
            .tree
            .drag_divider_to(&drag.divider, drag.grab_offset, x, y, rx, ry, w, h);
    }

    fn pane_snapshot(&self) -> PaneState {
        PaneState {
            doc: self.doc.clone(),
            saved_doc_revision: self.saved_doc_revision,
            vim: self.doc_vim.clone(),
            visual: self.vim_visual,
            last_find: self.vim_last_find,
            cursor: self.doc.cursor(),
            scroll: self.renderer.as_ref().map_or(0.0, |r| r.scroll_offset()),
            file: self.storage.as_ref().map(|s| s.db_path().to_path_buf()),
            page_id: self.page_id.clone(),
            title: self.page_title.clone(),
            tags: self.page_tags.clone(),
            cover_id: self.cover_id.clone(),
            cover_trim: self.cover_trim,
            cover_focal_x: self.cover_focal_x,
            cover_focal_y: self.cover_focal_y,
            cover_zoom: self.cover_zoom,
            cover_anim: self.cover_anim.value,
            caret_after: self.caret_after,
            source_blocks: self.source_blocks.clone(),
        }
    }

    /// Mirrors the active page's document (including its shared
    /// undo/redo history) and metadata into every inactive pane
    /// showing the same page, while leaving each pane's caret,
    /// scroll and caret-after preference independent.
    pub(crate) fn sync_linked_panes(&mut self) {
        let active_file = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
        let active_page = self.page_id.clone();
        let shared_title = self
            .title_edit
            .as_ref()
            .map(|edit| crate::app_links::effective_title_name(&edit.buffer))
            .unwrap_or_else(|| self.page_title.clone());
        let shared = SharedPageState {
            doc: &self.doc,
            vim: &self.doc_vim,
            title: &shared_title,
            tags: &self.page_tags,
            cover_id: self.cover_id.as_deref(),
            cover_trim: self.cover_trim,
            cover_focal_x: self.cover_focal_x,
            cover_focal_y: self.cover_focal_y,
            cover_zoom: self.cover_zoom,
            cover_anim: self.cover_anim.value,
            source_blocks: &self.source_blocks,
        };
        for state in self.panes.inactive.values_mut() {
            if state.file == active_file && state.page_id == active_page {
                merge_shared_page_state(state, &shared);
            }
        }
    }

    pub(crate) fn pane_split(&mut self, orientation: SplitOrientation) -> PaneId {
        let (x, y, width, height) = self.pane_work_rect();
        let active_rect = self
            .panes
            .tree
            .layout(x, y, width, height)
            .into_iter()
            .find(|rect| rect.id == self.panes.active);
        let Some(active_rect) = active_rect else {
            return self.panes.active;
        };
        let extent = match orientation {
            SplitOrientation::Vertical => active_rect.width,
            SplitOrientation::Horizontal => active_rect.height,
        };
        if extent < MIN_PANE_EXTENT * 2.0 {
            return self.panes.active;
        }
        let old_id = self.panes.active;
        let snapshot = self.pane_snapshot();
        let new_id = self.panes.split_active(orientation);
        self.panes.inactive.insert(old_id, snapshot);
        self.panes.active = new_id;
        new_id
    }

    pub(crate) fn pane_open_path(&mut self, path: &str) -> bool {
        let path = std::path::PathBuf::from(path);
        let path = if path.is_absolute() {
            path
        } else {
            self.library_dir
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from("."))
                .join(path)
        };
        if !path.exists() {
            eprintln!("No such file: {}", path.display());
            return false;
        }
        self.open_storage_at(path)
    }

    pub(crate) fn pane_focus(&mut self, id: PaneId) -> bool {
        if id == self.panes.active || !self.panes.tree.contains(id) {
            return false;
        }
        self.sync_storage(true);
        if self.title_edit.is_some() {
            self.commit_title_edit();
        }
        self.clear_active_document_selection();
        self.sync_linked_panes();
        let outgoing_id = self.panes.active;
        let active_file = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
        let active_page = self.page_id.clone();
        let outgoing = self.pane_snapshot();
        self.panes.inactive.insert(outgoing_id, outgoing);
        let Some(mut incoming) = self.panes.inactive.remove(&id) else {
            return false;
        };
        if incoming.file == active_file && incoming.page_id == active_page {
            // Mirrored view of the same page: keep the live shared
            // document (and its undo/redo history) instead of
            // reloading from storage; restore this pane's own caret
            // and scroll position.
            self.panes.active = id;
            self.doc.place_cursor(incoming.cursor, false);
            self.caret_after = incoming.caret_after;
            self.desired_column = None;
            self.scroll_spring = None;
            self.scroll_vel_ema = 0.0;
            self.last_caret_cursor = None;
            if let Some(renderer) = &mut self.renderer {
                renderer.set_scroll(incoming.scroll);
            }
            self.refresh_database_state();
            self.refresh_inspector();
            return true;
        }

        let same_workspace = self.storage.as_ref().map(|s| s.db_path()) == incoming.file.as_deref();
        if !same_workspace {
            if let Some(path) = incoming.file.clone() {
                if !self.open_storage_at(path) {
                    self.panes.inactive.insert(id, incoming);
                    return false;
                }
            } else {
                self.storage = None;
                self.page_id = None;
            }
        }
        if let Some(page) = incoming.page_id.as_deref()
            && self.page_id.as_deref() != Some(page)
            && !self.switch_to_page(page)
        {
            self.panes.inactive.insert(id, incoming);
            return false;
        }
        if same_workspace
            && let Some(page) = incoming.page_id.as_deref()
            && let Some(storage) = &self.storage
            && let Ok(Some((_, latest, _))) = storage.load_document(page)
        {
            let cursor = incoming.cursor;
            incoming.doc = latest;
            incoming.doc.place_cursor(cursor, false);
        }

        if incoming.page_id.is_none() || self.storage.is_none() {
            self.doc = incoming.doc;
        }
        self.doc.place_cursor(incoming.cursor, false);
        self.doc_vim = incoming.vim;
        self.vim_visual = incoming.visual;
        self.vim_last_find = incoming.last_find;
        self.caret_after = incoming.caret_after;
        self.source_blocks = incoming.source_blocks;
        self.panes.active = id;
        self.desired_column = None;
        self.scroll_spring = None;
        self.scroll_vel_ema = 0.0;
        self.last_caret_cursor = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.set_scroll(incoming.scroll);
        }
        self.refresh_database_state();
        self.refresh_inspector();
        true
    }

    pub(crate) fn pane_focus_direction(&mut self, dx: f32, dy: f32) -> bool {
        let (left, top, width, height) = self.pane_work_rect();
        let rects = self.panes.tree.layout(left, top, width, height);
        let Some(current) = rects.iter().find(|r| r.id == self.panes.active) else {
            return false;
        };
        let cx = current.x + current.width * 0.5;
        let cy = current.y + current.height * 0.5;
        let target = rects
            .iter()
            .filter(|r| r.id != current.id)
            .filter_map(|r| {
                let vx = r.x + r.width * 0.5 - cx;
                let vy = r.y + r.height * 0.5 - cy;
                let primary = vx * dx + vy * dy;
                (primary > 0.0 && (vx * dy - vy * dx).abs() <= primary).then_some((
                    primary,
                    vx * vx + vy * vy,
                    r.id,
                ))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        target.is_some_and(|(_, _, id)| self.pane_focus(id))
    }

    pub(crate) fn pane_close_active(&mut self) -> bool {
        if !self.panes.tree.contains(self.panes.active) {
            return false;
        }
        if self.panes.tree.layout(0.0, 0.0, 1.0, 1.0).len() <= 1 {
            return false;
        }
        self.sync_storage(true);
        if self.title_edit.is_some() {
            self.commit_title_edit();
        }
        self.clear_active_document_selection();
        self.sync_linked_panes();
        let old = self.panes.active;
        let (left, top, width, height) = self.pane_work_rect();
        let old_rect = self
            .panes
            .tree
            .layout(left, top, width, height)
            .into_iter()
            .find(|rect| rect.id == old);
        let active_file = self.storage.as_ref().map(|s| s.db_path().to_path_buf());
        let active_page = self.page_id.clone();
        self.panes.inactive.insert(old, self.pane_snapshot());
        if !self.panes.close_active() {
            return false;
        }
        if self
            .db_peek_pane
            .as_ref()
            .is_some_and(|(pid, _)| !self.panes.tree.contains(*pid))
        {
            self.db_peek_pane = None;
        }
        let (left, top, width, height) = self.pane_work_rect();
        let remaining = self.panes.tree.layout(left, top, width, height);
        let target = old_rect
            .map(|old_rect| {
                let ox = old_rect.x + old_rect.width * 0.5;
                let oy = old_rect.y + old_rect.height * 0.5;
                remaining
                    .iter()
                    .min_by(|a, b| {
                        let distance = |r: &PaneRect| {
                            let dx = r.x + r.width * 0.5 - ox;
                            let dy = r.y + r.height * 0.5 - oy;
                            dx * dx + dy * dy
                        };
                        distance(a).total_cmp(&distance(b))
                    })
                    .map_or(self.panes.active, |rect| rect.id)
            })
            .unwrap_or(self.panes.active);
        self.panes.active = target;
        // Restore the nearest surviving pane, not the first leaf.
        let incoming = self.panes.inactive.remove(&target);
        if let Some(incoming) = incoming {
            if incoming.file == active_file && incoming.page_id == active_page {
                // Mirrored view of the same page: keep the live shared
                // document (and its undo/redo history); restore only
                // this pane's own caret/scroll preferences.
                self.doc.place_cursor(incoming.cursor, false);
                self.vim_visual = None;
                self.vim_last_find = incoming.last_find;
                self.caret_after = incoming.caret_after;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_scroll(incoming.scroll);
                }
            } else {
                let file = incoming.file.clone();
                let mut storage_opened = false;
                if self.storage.as_ref().map(|s| s.db_path()) != file.as_deref() {
                    if let Some(path) = file {
                        storage_opened = self.open_storage_at(path);
                    }
                }
                let loaded_from_storage = if let Some(page) = incoming.page_id.as_deref() {
                    self.switch_to_page(page)
                } else {
                    storage_opened
                };
                // `switch_to_page` reloads the authoritative stored revision.
                // Keep it instead of replacing it with the pane's older
                // snapshot; only storage-less documents need the snapshot.
                if !loaded_from_storage {
                    self.doc = incoming.doc;
                }
                self.doc.place_cursor(incoming.cursor, false);
                self.doc_vim = incoming.vim;
                self.vim_visual = incoming.visual;
                self.vim_last_find = incoming.last_find;
                self.caret_after = incoming.caret_after;
                self.source_blocks = incoming.source_blocks;
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_scroll(incoming.scroll);
                }
            }
        }
        self.panes.inactive.remove(&old);
        true
    }

    pub(crate) fn pane_only_active(&mut self) {
        self.sync_storage(true);
        let keep = self.panes.active;
        self.panes.inactive.clear();
        self.panes.tree.only(keep);
    }
}

impl SplitNode {
    #[cfg(test)]
    pub(crate) fn leaf(id: PaneId) -> Self {
        Self::Leaf(id)
    }

    pub(crate) fn contains(&self, id: PaneId) -> bool {
        match self {
            Self::Leaf(leaf) => *leaf == id,
            Self::Split { children, .. } => children.iter().any(|n| n.contains(id)),
        }
    }

    /// Replaces `target` with a split containing the old and new panes.
    pub(crate) fn split(
        &mut self,
        target: PaneId,
        new: PaneId,
        orientation: SplitOrientation,
    ) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let old = Self::Leaf(*id);
                *self = Self::Split {
                    orientation,
                    children: vec![old, Self::Leaf(new)],
                    weights: vec![0.5, 0.5],
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { children, .. } => children
                .iter_mut()
                .any(|n| n.split(target, new, orientation)),
        }
    }

    /// Removes a leaf and collapses single-child split nodes.
    pub(crate) fn close(&mut self, id: PaneId) -> bool {
        let Self::Split {
            children, weights, ..
        } = self
        else {
            return false;
        };
        let Some(index) = children
            .iter()
            .position(|n| matches!(n, Self::Leaf(p) if *p == id))
        else {
            for child in children.iter_mut() {
                if child.close(id) {
                    collapse(self);
                    return true;
                }
            }
            return false;
        };
        children.remove(index);
        if index < weights.len() {
            weights.remove(index);
        }
        collapse(self);
        true
    }

    /// Retains only the target leaf, pruning every other branch.
    pub(crate) fn only(&mut self, target: PaneId) -> bool {
        if !self.contains(target) {
            return false;
        }
        *self = Self::Leaf(target);
        true
    }

    pub(crate) fn layout(&self, x: f32, y: f32, width: f32, height: f32) -> Vec<PaneRect> {
        let mut result = Vec::new();
        self.layout_into(x, y, width.max(0.0), height.max(0.0), &mut result);
        result
    }

    /// Finds the divider under `(x, y)` and returns its stable identity
    /// plus the pointer's offset from the boundary along its axis.
    pub(crate) fn divider_at(
        &self,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        w: f32,
        h: f32,
    ) -> Option<DividerHit> {
        self.divider_at_impl(x, y, rx, ry, w, h, &mut Vec::new())
    }

    fn divider_at_impl(
        &self,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        w: f32,
        h: f32,
        path: &mut Vec<usize>,
    ) -> Option<DividerHit> {
        let Self::Split {
            orientation,
            children,
            weights,
        } = self
        else {
            return None;
        };
        let extent = if *orientation == SplitOrientation::Vertical {
            w
        } else {
            h
        };
        let extents = child_extents(*orientation, children, weights, extent);
        let mut cursor = 0.0;
        for (i, child_extent) in extents.iter().copied().enumerate() {
            let child_start = cursor;
            cursor += child_extent;
            let in_band = match orientation {
                SplitOrientation::Vertical => y >= ry && y <= ry + h,
                SplitOrientation::Horizontal => x >= rx && x <= rx + w,
            };
            let offset = match orientation {
                SplitOrientation::Vertical => x - (rx + cursor),
                SplitOrientation::Horizontal => y - (ry + cursor),
            };
            if i + 1 < children.len() && in_band && offset.abs() <= DIVIDER_HIT_HALF {
                return Some(DividerHit {
                    divider: DividerRef {
                        path: path.clone(),
                        boundary: i,
                    },
                    grab_offset: offset,
                    orientation: *orientation,
                });
            }
            let child_rect = match orientation {
                SplitOrientation::Vertical => (rx + child_start, ry, child_extent, h),
                SplitOrientation::Horizontal => (rx, ry + child_start, w, child_extent),
            };
            path.push(i);
            let hit = children[i].divider_at_impl(
                x,
                y,
                child_rect.0,
                child_rect.1,
                child_rect.2,
                child_rect.3,
                path,
            );
            path.pop();
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    /// Moves a captured divider so it follows `(x, y)` minus
    /// `grab_offset`, respecting the minimum extent of both children.
    pub(crate) fn drag_divider_to(
        &mut self,
        divider: &DividerRef,
        grab_offset: f32,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        w: f32,
        h: f32,
    ) -> bool {
        self.drag_divider_to_impl(
            &divider.path,
            divider.boundary,
            grab_offset,
            x,
            y,
            rx,
            ry,
            w,
            h,
        )
    }

    fn drag_divider_to_impl(
        &mut self,
        path: &[usize],
        boundary: usize,
        grab_offset: f32,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        w: f32,
        h: f32,
    ) -> bool {
        let Self::Split {
            orientation,
            children,
            weights,
        } = self
        else {
            return false;
        };
        if path.is_empty() {
            let extent = if *orientation == SplitOrientation::Vertical {
                w
            } else {
                h
            };
            if extent <= 0.0 || boundary + 1 >= children.len() {
                return false;
            }
            if weights.len() < children.len() {
                weights.resize(children.len(), 1.0);
            }
            let origin = if *orientation == SplitOrientation::Vertical {
                rx
            } else {
                ry
            };
            let pointer = if *orientation == SplitOrientation::Vertical {
                x
            } else {
                y
            };
            let extents = child_extents(*orientation, children, weights, extent);
            let pair = weights[boundary] + weights[boundary + 1];
            let pair_extent = extents[boundary] + extents[boundary + 1];
            let left_min = children[boundary].minimum_extent(*orientation);
            let right_min = children[boundary + 1].minimum_extent(*orientation);
            let pair_slack = pair_extent - left_min - right_min;
            if pair_slack <= 0.0 || pair <= 0.0 {
                return false;
            }
            // Convert the desired pixel extent back into the weight
            // scale used by `child_extents` (minimums + slack * weights).
            let desired = (pointer - grab_offset - origin).clamp(left_min, pair_extent - right_min);
            let first = ((desired - left_min) / pair_slack * pair).clamp(0.0, pair);
            weights[boundary] = first;
            weights[boundary + 1] = pair - first;
            return true;
        }
        let Some(&child_index) = path.first() else {
            return false;
        };
        let extent = if *orientation == SplitOrientation::Vertical {
            w
        } else {
            h
        };
        let extents = child_extents(*orientation, children, weights, extent);
        let start: f32 = extents.iter().take(child_index).sum();
        let child_extent = extents.get(child_index).copied().unwrap_or(0.0);
        let child_rect = match orientation {
            SplitOrientation::Vertical => (rx + start, ry, child_extent, h),
            SplitOrientation::Horizontal => (rx, ry + start, w, child_extent),
        };
        let Some(child) = children.get_mut(child_index) else {
            return false;
        };
        child.drag_divider_to_impl(
            &path[1..],
            boundary,
            grab_offset,
            x,
            y,
            child_rect.0,
            child_rect.1,
            child_rect.2,
            child_rect.3,
        )
    }

    fn layout_into(&self, x: f32, y: f32, width: f32, height: f32, out: &mut Vec<PaneRect>) {
        match self {
            Self::Leaf(id) => out.push(PaneRect {
                id: *id,
                x,
                y,
                width,
                height,
            }),
            Self::Split {
                orientation,
                children,
                weights,
            } => {
                if children.is_empty() {
                    return;
                }
                let available = match orientation {
                    SplitOrientation::Vertical => width,
                    SplitOrientation::Horizontal => height,
                };
                let extents = child_extents(*orientation, children, weights, available);
                let mut cursor = 0.0;
                for (i, child) in children.iter().enumerate() {
                    let extent = if i + 1 == children.len() {
                        (available - cursor).max(0.0)
                    } else {
                        extents[i]
                    };
                    match orientation {
                        SplitOrientation::Vertical => {
                            child.layout_into(x + cursor, y, extent, height, out)
                        }
                        SplitOrientation::Horizontal => {
                            child.layout_into(x, y + cursor, width, extent, out)
                        }
                    }
                    cursor += extent;
                }
            }
        }
    }

    fn minimum_extent(&self, axis: SplitOrientation) -> f32 {
        match self {
            Self::Leaf(_) => MIN_PANE_EXTENT,
            Self::Split {
                orientation,
                children,
                ..
            } if *orientation == axis => children
                .iter()
                .map(|child| child.minimum_extent(axis))
                .sum(),
            Self::Split { children, .. } => children
                .iter()
                .map(|child| child.minimum_extent(axis))
                .fold(0.0, f32::max),
        }
    }

    /// Adjusts the boundary after `child_index`, preserving the pair's total.
    #[cfg(test)]
    pub(crate) fn resize(
        &mut self,
        orientation: SplitOrientation,
        child_index: usize,
        delta_fraction: f32,
    ) -> bool {
        let Self::Split {
            orientation: own,
            children,
            weights,
        } = self
        else {
            return false;
        };
        if *own != orientation || child_index + 1 >= children.len() {
            return false;
        }
        let Some(left) = weights.get(child_index).copied() else {
            return false;
        };
        let Some(right) = weights.get(child_index + 1).copied() else {
            return false;
        };
        let total = left + right;
        let next = (left + delta_fraction * total).clamp(total * 0.1, total * 0.9);
        weights[child_index] = next;
        weights[child_index + 1] = total - next;
        true
    }
}

fn collapse(node: &mut SplitNode) {
    if let SplitNode::Split { children, .. } = node {
        if children.len() == 1 {
            *node = children.remove(0);
        }
    }
}

/// Extents of a split's children along `orientation`, honoring each
/// subtree's minimum extent whenever the available space allows it.
/// Shared by layout, divider drawing/hit-testing and dragging so all
/// three agree even after the window shrinks below the minimum.
fn child_extents(
    orientation: SplitOrientation,
    children: &[SplitNode],
    weights: &[f32],
    available: f32,
) -> Vec<f32> {
    if children.is_empty() {
        return Vec::new();
    }
    let weight_at = |i: usize| weights.get(i).copied().unwrap_or(1.0).max(0.0);
    let total: f32 = (0..children.len()).map(weight_at).sum();
    let total = if total > 0.0 {
        total
    } else {
        children.len() as f32
    };
    let mins: Vec<f32> = children
        .iter()
        .map(|child| child.minimum_extent(orientation))
        .collect();
    let min_sum: f32 = mins.iter().sum();
    if available >= min_sum {
        let slack = available - min_sum;
        mins.iter()
            .enumerate()
            .map(|(i, min)| min + slack * weight_at(i) / total)
            .collect()
    } else if min_sum > 0.0 {
        // Window is smaller than all minimums combined: scale them
        // down proportionally so no child collapses to zero.
        mins.iter().map(|min| available * min / min_sum).collect()
    } else {
        (0..children.len())
            .map(|i| available * weight_at(i) / total)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_layout_and_resize_preserve_total_extent() {
        let mut tree = SplitNode::leaf(PaneId(1));
        assert!(tree.split(PaneId(1), PaneId(2), SplitOrientation::Vertical));
        assert!(tree.split(PaneId(2), PaneId(3), SplitOrientation::Horizontal));
        let rects = tree.layout(10.0, 20.0, 800.0, 600.0);
        assert_eq!(rects.len(), 3);
        assert_eq!((rects[0].width, rects[0].height), (400.0, 600.0));
        assert_eq!((rects[1].width, rects[1].height), (400.0, 300.0));
        assert_eq!((rects[2].width, rects[2].height), (400.0, 300.0));
        assert!(tree.resize(SplitOrientation::Vertical, 0, 0.1));
        let rects = tree.layout(0.0, 0.0, 800.0, 600.0);
        assert!((rects[0].width + rects[1].width - 800.0).abs() < 0.01);
    }

    #[test]
    fn divider_drag_keeps_leaf_panes_above_minimum_extent() {
        let mut tree = SplitNode::leaf(PaneId(1));
        tree.split(PaneId(1), PaneId(2), SplitOrientation::Vertical);
        let hit = tree
            .divider_at(500.0, 100.0, 0.0, 0.0, 1000.0, 600.0)
            .unwrap();
        assert!(tree.drag_divider_to(
            &hit.divider,
            hit.grab_offset,
            900.0,
            100.0,
            0.0,
            0.0,
            1000.0,
            600.0
        ));
        let rects = tree.layout(0.0, 0.0, 1000.0, 600.0);
        assert!(rects.iter().all(|rect| rect.width >= MIN_PANE_EXTENT));
        assert!((rects[0].width + rects[1].width - 1000.0).abs() < 0.01);
        // Dragging far past the limit still respects the minimum.
        assert!(tree.drag_divider_to(
            &hit.divider,
            hit.grab_offset,
            2000.0,
            100.0,
            0.0,
            0.0,
            1000.0,
            600.0
        ));
        let rects = tree.layout(0.0, 0.0, 1000.0, 600.0);
        assert_eq!(rects[1].width, MIN_PANE_EXTENT);
    }

    #[test]
    fn divider_drag_follows_pointer_continuously() {
        let mut tree = SplitNode::leaf(PaneId(1));
        tree.split(PaneId(1), PaneId(2), SplitOrientation::Vertical);
        // Grab 3px off-center: the offset must be preserved throughout.
        let hit = tree
            .divider_at(503.0, 100.0, 0.0, 0.0, 1000.0, 600.0)
            .unwrap();
        assert_eq!(hit.grab_offset, 3.0);
        for step in 0..=30 {
            let x = 503.0 + step as f32 * 10.0;
            assert!(tree.drag_divider_to(
                &hit.divider,
                hit.grab_offset,
                x,
                100.0,
                0.0,
                0.0,
                1000.0,
                600.0
            ));
            let rects = tree.layout(0.0, 0.0, 1000.0, 600.0);
            let expected = (x - 3.0).min(1000.0 - MIN_PANE_EXTENT);
            assert!(
                (rects[0].width - expected).abs() < 0.01,
                "step {step}: divider at {}, expected {}",
                rects[0].width,
                expected
            );
        }
        // Reversing direction tracks just as smoothly.
        assert!(tree.drag_divider_to(
            &hit.divider,
            hit.grab_offset,
            400.0,
            100.0,
            0.0,
            0.0,
            1000.0,
            600.0
        ));
        let rects = tree.layout(0.0, 0.0, 1000.0, 600.0);
        assert!((rects[0].width - 397.0).abs() < 0.01);
    }

    #[test]
    fn close_collapses_and_only_prunes_tree() {
        let mut tree = SplitNode::leaf(PaneId(1));
        tree.split(PaneId(1), PaneId(2), SplitOrientation::Vertical);
        tree.split(PaneId(2), PaneId(3), SplitOrientation::Horizontal);
        assert!(tree.close(PaneId(3)));
        assert!(tree.contains(PaneId(2)));
        assert!(tree.only(PaneId(1)));
        assert_eq!(tree, SplitNode::Leaf(PaneId(1)));
    }

    #[test]
    fn nested_dividers_hit_and_resize_in_local_coordinates() {
        let mut tree = SplitNode::leaf(PaneId(1));
        tree.split(PaneId(1), PaneId(2), SplitOrientation::Vertical);
        tree.split(PaneId(2), PaneId(3), SplitOrientation::Horizontal);
        let hit = tree
            .divider_at(600.0, 300.0, 0.0, 0.0, 800.0, 600.0)
            .unwrap();
        assert!(tree.drag_divider_to(
            &hit.divider,
            hit.grab_offset,
            600.0,
            320.0,
            0.0,
            0.0,
            800.0,
            600.0
        ));
        let rects = tree.layout(0.0, 0.0, 800.0, 600.0);
        assert!((rects[1].height - 320.0).abs() < 0.01);
        assert!((rects[2].height - 280.0).abs() < 0.01);
        assert!((rects[0].width + rects[1].width - 800.0).abs() < 0.01);
    }

    #[test]
    fn layout_preserves_minimum_horizontal_extent_when_window_shrinks() {
        let mut tree = SplitNode::leaf(PaneId(1));
        tree.split(PaneId(1), PaneId(2), SplitOrientation::Horizontal);
        // Available height is smaller than two minimums: no child may
        // collapse to a tiny sliver that breaks scrollbars/headers.
        let rects = tree.layout(0.0, 0.0, 800.0, 300.0);
        assert_eq!(rects.len(), 2);
        assert!(rects.iter().all(|r| r.height >= 140.0));
        assert!((rects[0].height + rects[1].height - 300.0).abs() < 0.01);
        // Once there is enough room, both meet the full minimum.
        let rects = tree.layout(0.0, 0.0, 800.0, 600.0);
        assert!(rects.iter().all(|r| r.height >= MIN_PANE_EXTENT));
    }

    #[test]
    fn pane_set_allocates_unique_ids_and_closes_to_a_live_leaf() {
        let mut panes = PaneSet::new();
        let second = panes.split_active(SplitOrientation::Vertical);
        let third = panes.split_active(SplitOrientation::Horizontal);
        assert_ne!(second, third);
        assert_eq!(panes.tree.layout(0.0, 0.0, 10.0, 10.0).len(), 3);
        panes.active = third;
        assert!(panes.close_active());
        assert!(panes.tree.contains(panes.active));
        assert_eq!(panes.tree.layout(0.0, 0.0, 10.0, 10.0).len(), 2);
    }

    #[test]
    fn linked_pane_mirrors_content_metadata_and_undo_history() {
        use editor_core::{Block, BlockKind};
        let mut doc = Document::from_blocks(vec![Block::new(BlockKind::Paragraph, "hello")]);
        doc.place_cursor(Cursor::new(0, 5), false);
        doc.insert_char('!');
        let cursor = Cursor::new(0, 0);
        let mut pane = PaneState {
            doc: Document::new(),
            saved_doc_revision: 0,
            vim: VimEngine::new(),
            visual: None,
            last_find: None,
            cursor,
            scroll: 42.0,
            file: None,
            page_id: Some("page".to_owned()),
            title: String::new(),
            tags: Vec::new(),
            cover_id: None,
            cover_trim: None,
            cover_focal_x: 0.5,
            cover_focal_y: 0.5,
            cover_zoom: 1.0,
            cover_anim: 0.0,
            caret_after: true,
            source_blocks: std::collections::HashSet::new(),
        };
        let tags = vec!["tag".to_owned()];
        let source_blocks = std::collections::HashSet::new();
        let shared = SharedPageState {
            doc: &doc,
            vim: &VimEngine::new(),
            title: "Title",
            tags: &tags,
            cover_id: Some("cover"),
            cover_trim: None,
            cover_focal_x: 0.25,
            cover_focal_y: 0.75,
            cover_zoom: 1.5,
            cover_anim: 1.0,
            source_blocks: &source_blocks,
        };
        merge_shared_page_state(&mut pane, &shared);
        assert_eq!(pane.doc.blocks()[0].plain_text(), "hello!");
        assert_eq!(pane.doc.cursor(), cursor);
        assert_eq!(pane.scroll, 42.0);
        assert!(pane.caret_after);
        assert_eq!(pane.title, "Title");
        assert_eq!(pane.tags, tags);
        assert_eq!(pane.cover_id.as_deref(), Some("cover"));
        assert!((pane.cover_zoom - 1.5).abs() < 0.001);
        // Shared undo history: undo/redo from the mirrored pane works
        // on the edit made in the source document.
        assert!(pane.doc.undo());
        assert_eq!(pane.doc.blocks()[0].plain_text(), "hello");
        assert!(pane.doc.redo());
        assert_eq!(pane.doc.blocks()[0].plain_text(), "hello!");
    }
}

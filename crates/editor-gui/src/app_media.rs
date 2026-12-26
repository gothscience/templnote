//! Media blocks: ingesting files, audio/video playback.

use super::*;

/// Bounding rect (fractions of width/height) of pixels with
/// alpha >= 250 — the fully opaque content of an RGBA image.
/// Semi-transparent edge ramps (soft shadow/alpha falloff at
/// screenshot borders) are excluded: stretched across the band
/// they would otherwise read as dark strips at the edges. Fully
/// opaque (or fully transparent) images report the full rect.
#[cfg(test)]
fn transparent_trim(img: &image::RgbaImage) -> [f32; 4] {
    transparent_trim_rgba(img.as_raw(), img.width(), img.height())
}

/// Same trim scan over raw RGBA bytes (used on the downscaled
/// image on the background decode worker).
pub(crate) fn transparent_trim_rgba(rgba: &[u8], w: u32, h: u32) -> [f32; 4] {
    if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    for y in 0..h {
        let row = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            if rgba[row + (x as usize) * 4 + 3] >= 250 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if min_x > max_x {
        return [0.0, 0.0, 1.0, 1.0];
    }
    [
        min_x as f32 / w as f32,
        min_y as f32 / h as f32,
        (max_x + 1) as f32 / w as f32,
        (max_y + 1) as f32 / h as f32,
    ]
}

/// Stages `data` in a uniquely-named temp file created with
/// `create_new` (O_EXCL): predictable names in the shared temp
/// dir would let a local attacker pre-plant a symlink and have
/// the write (and the later `xdg-open`/ffmpeg read) follow it to
/// an arbitrary path. Returns None on failure (partial files are
/// removed).
fn stage_temp_file(prefix: &str, extension: &str, data: &[u8]) -> Option<PathBuf> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // Nanosecond entropy makes the name unguessable enough that
    // a local attacker cannot pre-create the next candidates to
    // force staging failures; mode 0o600 keeps staged private
    // attachments unreadable to other local users.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..100 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{nanos}-{n}{extension}",
            std::process::id()
        ));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(mut file) => {
                if file.write_all(data).is_err() {
                    let _ = std::fs::remove_file(&path);
                    return None;
                }
                return Some(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!("Failed to stage temp file: {e}");
                return None;
            }
        }
    }
    None
}

impl App {
    pub(crate) fn refresh_media_cache(&mut self) {
        let Some(storage) = &self.storage else {
            return;
        };
        // Every live pane (active + inactive split leaves) needs its
        // attachments and cover retained; pruning to the active page
        // alone made unfocused covers vanish and forced slow re-decodes
        // whenever focus returned to a pane with a different page.
        let mut keep: HashSet<String> = HashSet::new();
        let mut images: HashSet<String> = HashSet::new();
        let collect = |doc: &editor_core::Document,
                       cover_id: Option<&String>,
                       keep: &mut HashSet<String>,
                       images: &mut HashSet<String>| {
            for block in doc.flat_blocks() {
                if let Some(att_id) = &block.attachment_id {
                    keep.insert(att_id.clone());
                    if block.kind == BlockKind::Image {
                        images.insert(att_id.clone());
                    }
                }
            }
            if let Some(cover_id) = cover_id {
                keep.insert(cover_id.clone());
                images.insert(cover_id.clone());
            }
        };
        collect(&self.doc, self.cover_id.as_ref(), &mut keep, &mut images);
        for (&id, state) in &self.panes.inactive {
            if self.panes.tree.contains(id) {
                collect(&state.doc, state.cover_id.as_ref(), &mut keep, &mut images);
            }
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.prune_media(&keep);
        }
        // Queue image/cover attachments for the background worker
        // (which reads the blob and decodes it), or fetch just the
        // filename for audio/video. No image bytes touch the UI thread.
        let db_path = storage.db_path().to_path_buf();
        for att_id in &keep {
            let (has_media, has_label) = self.renderer.as_ref().map_or((false, false), |r| {
                (r.has_media(att_id), r.has_media_label(att_id))
            });
            if !has_media && images.contains(att_id) {
                if let Some(renderer) = &mut self.renderer {
                    renderer.queue_attachment(att_id.clone(), db_path.clone());
                }
                continue;
            }
            if !has_label
                && let Ok(Some((filename, _mime))) = storage.get_attachment_info(att_id)
                && let Some(renderer) = &mut self.renderer
            {
                renderer.set_media_label(att_id, &filename);
            }
        }
    }

    // ----- page cover -----

    /// Cover band height: always based on the full editor width
    /// (the band spans edge to edge; panels draw over its sides).
    fn cover_band_height(&self) -> f32 {
        renderer::cover_band_height(self.logical_window_width())
    }

    /// Keeps the viewport content steady while the cover band
    /// grows/shrinks: shift scroll by the height delta so the
    /// caret's block doesn't jump (only when already scrolled).
    fn adjust_scroll_for_cover(&mut self, delta: f32) {
        if let Some(renderer) = &mut self.renderer {
            let cur = renderer.scroll_offset();
            if cur > 0.0 {
                renderer.set_scroll((cur + delta).clamp(0.0, renderer.max_scroll()));
            }
        }
    }

    /// Picks a cover image (file dialog → attachment → page meta).
    /// A first cover springs the band open, pushing content down;
    /// changing an existing cover crossfades in place.
    pub(crate) fn pick_cover_image(&mut self) {
        let Some(path) = pick_file_dialog("Choose cover image", Some(PickFilter::Images)) else {
            return;
        };
        let Some((kind, id)) = self.ingest_media_path(&path) else {
            return;
        };
        if kind != BlockKind::Image {
            eprintln!("Cover must be an image: {}", path.display());
            return;
        }
        let is_new = self.cover_id.is_none();
        self.cover_id = Some(id);
        self.cover_trim = None;
        self.cover_focal_x = 0.5;
        self.cover_focal_y = 0.5;
        self.cover_zoom = 1.0;
        self.persist_cover_now();
        // The background decoder measures transparent borders and
        // `apply_decoded_cover_trims` persists them; refresh below
        // queues the new cover for decoding.
        self.page_meta.remove("cover_trim_v2");
        if is_new {
            self.adjust_scroll_for_cover(self.cover_band_height());
            self.cover_anim.retarget(1.0);
        }
        self.refresh_media_cache();
        self.request_redraw();
    }

    /// Removes the cover: band springs closed, content glides up.
    /// Attachment bytes stay in the store (dedupe-shared ids).
    pub(crate) fn remove_cover(&mut self) {
        if self.cover_id.is_none() {
            return;
        }
        self.cover_id = None;
        self.cover_focal_x = 0.5;
        self.cover_focal_y = 0.5;
        self.cover_zoom = 1.0;
        self.cover_drag = None;
        self.persist_cover_now();
        self.adjust_scroll_for_cover(-self.cover_band_height());
        self.cover_anim.retarget(0.0);
        self.refresh_media_cache();
        self.request_redraw();
    }

    /// Drag-pan on the cover band: the image follows the pointer,
    /// clamped so the band always stays covered. Persisted on
    /// release (`finish_cover_drag`).
    pub(crate) fn handle_cover_motion(&mut self, lx: f32, ly: f32) {
        let Some(drag) = &self.cover_drag else {
            return;
        };
        let (dx, dy, sfx, sfy) = (
            lx - drag.start_x,
            ly - drag.start_y,
            drag.start_focal_x,
            drag.start_focal_y,
        );
        let (range_x, range_y) = self
            .renderer
            .as_ref()
            .map_or((0.0, 0.0), |r| r.cover_ranges());
        if range_x > 0.0 {
            self.cover_focal_x = (sfx - dx / range_x).clamp(0.0, 1.0);
        }
        if range_y > 0.0 {
            self.cover_focal_y = (sfy - dy / range_y).clamp(0.0, 1.0);
        }
    }

    pub(crate) fn finish_cover_drag(&mut self) {
        if self.cover_drag.take().is_some() {
            self.persist_cover_now();
            self.request_redraw();
        }
    }

    /// Wheel over the cover zooms (anchored at the pointer),
    /// clamped to 1x..4x — never out past cover-fit. Returns true
    /// when the wheel event was consumed by the cover.
    pub(crate) fn handle_cover_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        if self.cover_id.is_none() {
            return false;
        }
        let (lx, ly) = self.logical_mouse_pos();
        let dy = match delta {
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
        };
        if dy == 0.0 {
            return false;
        }
        let new_zoom = (self.cover_zoom * (dy * 0.18).exp()).clamp(1.0, 4.0);
        if (new_zoom - self.cover_zoom).abs() < 1e-4 {
            // At the zoom limit: still consume the wheel event so
            // the page doesn't scroll away under the cursor.
            return self
                .renderer
                .as_ref()
                .is_some_and(|r| r.point_in_cover_band(lx, ly));
        }
        let anchor = {
            let Some(renderer) = &self.renderer else {
                return false;
            };
            if !renderer.point_in_cover_band(lx, ly) {
                return false;
            }
            renderer.cover_zoom_anchor(
                lx,
                ly,
                self.cover_focal_x,
                self.cover_focal_y,
                self.cover_zoom,
                new_zoom,
            )
        };
        if let Some((fx, fy)) = anchor {
            self.cover_focal_x = fx;
            self.cover_focal_y = fy;
        }
        self.cover_zoom = new_zoom;
        self.persist_cover();
        true
    }

    /// Applies transparent-border trim rects measured by the
    /// background image decoder. Opaque images store the full-rect
    /// sentinel (no trim, no re-scan on reload); every pane showing
    /// that cover updates immediately.
    pub(crate) fn apply_decoded_cover_trims(&mut self) {
        let Some(trims) = self
            .renderer
            .as_mut()
            .map(|r| r.take_decoded_cover_trims())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        for (id, rect) in trims {
            let trim = if rect == [0.0, 0.0, 1.0, 1.0] {
                None
            } else {
                Some(rect)
            };
            let sentinel = trim.unwrap_or([0.0, 0.0, 1.0, 1.0]);
            let value = serde_json::json!([sentinel[0], sentinel[1], sentinel[2], sentinel[3]]);
            let active_owner = self.cover_id.as_deref() == Some(id.as_str());
            let owner_page = if active_owner {
                self.page_id.clone()
            } else {
                self.panes
                    .inactive
                    .values()
                    .find(|s| s.cover_id.as_deref() == Some(id.as_str()))
                    .and_then(|s| s.page_id.clone())
            };
            if active_owner && !self.page_meta.contains_key("cover_trim_v2") {
                self.cover_trim = trim;
                self.page_meta
                    .insert("cover_trim_v2".to_owned(), value.clone());
                self.persist_cover();
            } else if let Some(page_id) = owner_page {
                // Persist the trim for an inactive page too, so
                // focusing it later doesn't lose the measured rect.
                if let Some(storage) = &mut self.storage {
                    let _ = storage.set_page_meta_batch(
                        &page_id,
                        &[("cover_trim_v2".to_owned(), value.clone())],
                    );
                }
            }
            for state in self.panes.inactive.values_mut() {
                if state.cover_id.as_deref() == Some(id.as_str()) {
                    state.cover_trim = trim;
                }
            }
            if active_owner && let Some(renderer) = &mut self.renderer {
                renderer.bump_scene_epoch();
            }
        }
    }

    pub(crate) fn toggle_audio(&mut self, attachment_id: &str) {
        if self.audio_playing.as_deref() == Some(attachment_id)
            && let Some(player) = &self.audio_player
        {
            if player.is_paused() {
                player.play();
            } else {
                player.pause();
            }
            return;
        }
        let data = match &self.storage {
            Some(storage) => match storage.get_attachment(attachment_id) {
                Ok(Some(data)) => data.data,
                _ => {
                    eprintln!("Audio attachment not found: {attachment_id}");
                    return;
                }
            },
            None => return,
        };
        if self.audio_handle.is_none() {
            match rodio::DeviceSinkBuilder::open_default_sink() {
                Ok(handle) => self.audio_handle = Some(handle),
                Err(e) => {
                    eprintln!("Failed to open audio device: {e}");
                    return;
                }
            }
        }
        let handle = self.audio_handle.as_ref().unwrap();
        let player = rodio::Player::connect_new(handle.mixer());
        match rodio::Decoder::try_from(IoCursor::new(data)) {
            Ok(source) => {
                player.append(source);
                self.audio_player = Some(player);
                self.audio_playing = Some(attachment_id.to_owned());
            }
            Err(e) => eprintln!("Failed to decode audio: {e}"),
        }
    }

    pub(crate) fn toggle_video(&mut self, attachment_id: &str) {
        if let Some(player) = self.videos.get_mut(attachment_id) {
            player.playing = !player.playing;
            player.paused_since = if player.playing {
                None
            } else {
                Some(Instant::now())
            };
            if !self.videos.values().any(|p| p.playing) {
                self.video_deadline = None;
            } else if self.video_deadline.is_none() {
                self.video_deadline = Some(Instant::now());
            }
            return;
        }
        let (data, filename) = match &self.storage {
            Some(storage) => match storage.get_attachment(attachment_id) {
                Ok(Some(data)) => (data.data, data.filename.clone()),
                _ => {
                    eprintln!("Video attachment not found: {attachment_id}");
                    return;
                }
            },
            None => return,
        };
        // Sanitize both parts: ids/extensions come from the
        // document DB and must never escape the temp dir.
        let safe = |s: &str| -> String {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        let extension = Path::new(&filename)
            .extension()
            .map(|ext| format!(".{}", safe(&ext.to_string_lossy())))
            .unwrap_or_else(|| ".media".to_owned());
        let Some(temp_path) = stage_temp_file(
            &format!("templnote-video-{}", safe(attachment_id)),
            &extension,
            &data,
        ) else {
            eprintln!("Failed to stage video file");
            return;
        };
        let (width, height) = probe_video_dimensions(&temp_path);
        let mut child = match Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-nostdin",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&temp_path)
            .args([
                "-vf",
                &format!("fps=30,scale={width}:{height}"),
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => {
                eprintln!("Failed to start ffmpeg video decoder: {e}");
                let _ = std::fs::remove_file(&temp_path);
                return;
            }
        };
        let mut stdout = child.stdout.take().unwrap();
        let (sender, receiver) = sync_channel::<VideoFrame>(3);
        std::thread::spawn(move || {
            let frame_size = (width * height * 4) as usize;
            loop {
                let mut buffer = vec![0u8; frame_size];
                if stdout.read_exact(&mut buffer).is_err() {
                    break;
                }
                let frame = VideoFrame {
                    width,
                    height,
                    data: buffer,
                };
                if sender.send(frame).is_err() {
                    break;
                }
            }
            // Kill before waiting: when the receiver is dropped
            // (player evicted/closed) a spinning ffmpeg would
            // otherwise block in wait() forever as an orphan.
            let _ = child.kill();
            let _ = child.wait();
        });
        // Bound retained decoder threads/processes: evict a
        // paused player (preferring the longest-paused) before
        // inserting beyond the cap. Dropping the receiver makes
        // the reader thread kill+ reap ffmpeg (see thread end).
        while self.videos.len() >= 4 {
            let victim = self
                .videos
                .iter()
                .filter(|(_, p)| !p.playing)
                .min_by_key(|(_, p)| p.paused_since)
                .map(|(id, _)| id.clone())
                .or_else(|| self.videos.keys().next().cloned());
            match victim {
                Some(id) => {
                    self.videos.remove(&id);
                }
                None => break,
            }
        }
        self.videos.insert(
            attachment_id.to_owned(),
            VideoPlayer {
                receiver,
                frame: None,
                playing: true,
                paused_since: None,
                temp_path,
            },
        );
        if self.video_deadline.is_none() {
            self.video_deadline = Some(Instant::now());
        }
    }

    pub(crate) fn poll_videos(&mut self) {
        // Evict players paused for over 10s: their decoder
        // thread, ffmpeg process, staged temp file, and last
        // frame otherwise live until the next page switch.
        let now = Instant::now();
        let expired: Vec<String> = self
            .videos
            .iter()
            .filter(|(_, p)| {
                !p.playing
                    && p.paused_since.is_some_and(|t| {
                        now.duration_since(t) >= std::time::Duration::from_secs(10)
                    })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.videos.remove(&id);
        }
        if self.videos.is_empty() {
            self.video_deadline = None;
        }
        let mut updates: Vec<(String, Arc<VideoFrame>)> = Vec::new();
        for (id, player) in &mut self.videos {
            if !player.playing {
                continue;
            }
            let mut latest = None;
            while let Ok(frame) = player.receiver.try_recv() {
                latest = Some(frame);
            }
            if let Some(frame) = latest {
                let frame = Arc::new(frame);
                player.frame = Some(Arc::clone(&frame));
                updates.push((id.clone(), frame));
            }
        }
        if let Some(renderer) = &mut self.renderer {
            for (id, frame) in updates {
                renderer.set_video_frame(&id, frame.width, frame.height, &frame.data);
            }
        }
    }

    pub(crate) fn open_attachment_externally(&mut self, attachment_id: &str) {
        let Some(storage) = &self.storage else {
            return;
        };
        let Ok(Some(data)) = storage.get_attachment(attachment_id) else {
            return;
        };
        let mut safe_name: String = data
            .filename
            .chars()
            .take(64)
            .map(|c| {
                if c.is_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        // Keep only the most recently staged external file: the
        // previous one has long been opened by now, so removing
        // it here bounds temp-file accumulation to one file.
        if let Some(old) = self.last_external_temp.take() {
            let _ = std::fs::remove_file(old);
        }
        // Executable/script extensions (e.g. a crafted `.desktop`
        // or `.sh` attachment) are stripped and the staged copy
        // gets a `.bin` suffix so the system opener cannot run it.
        let suffix = if executable_extension_denied(Path::new(&data.filename)) {
            if let Some(dot) = safe_name.rfind('.')
                && dot > 0
            {
                safe_name.truncate(dot);
            }
            ".bin"
        } else {
            ""
        };
        let Some(path) =
            stage_temp_file(&format!("templnote-open-{safe_name}"), suffix, &data.data)
        else {
            return;
        };
        if let Err(e) = Command::new("xdg-open").arg(&path).spawn() {
            let _ = std::fs::remove_file(&path);
            eprintln!("Failed to open attachment externally: {e}");
        } else {
            self.last_external_temp = Some(path);
        }
    }

    pub(crate) fn ingest_media_path(&mut self, path: &Path) -> Option<(BlockKind, String)> {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (kind, mime) = match extension.as_str() {
            "png" => (BlockKind::Image, "image/png"),
            "jpg" | "jpeg" => (BlockKind::Image, "image/jpeg"),
            "gif" => (BlockKind::Image, "image/gif"),
            "webp" => (BlockKind::Image, "image/webp"),
            "bmp" => (BlockKind::Image, "image/bmp"),
            "mp3" => (BlockKind::Audio, "audio/mpeg"),
            "wav" => (BlockKind::Audio, "audio/wav"),
            "ogg" => (BlockKind::Audio, "audio/ogg"),
            "flac" => (BlockKind::Audio, "audio/flac"),
            "m4a" => (BlockKind::Audio, "audio/mp4"),
            "mp4" => (BlockKind::Video, "video/mp4"),
            "webm" => (BlockKind::Video, "video/webm"),
            "mov" => (BlockKind::Video, "video/quicktime"),
            "mkv" => (BlockKind::Video, "video/x-matroska"),
            _ => (BlockKind::File, "application/octet-stream"),
        };
        // Refuse absurd files (and non-regular files like FIFOs,
        // whose metadata length is 0) before reading them whole
        // into RAM/SQLite; bound the read itself so a file that
        // grows after stat cannot exceed the cap either.
        const MAX_MEDIA_BYTES: u64 = 512 * 1024 * 1024;
        match std::fs::metadata(path) {
            Ok(meta) if !meta.is_file() || meta.len() > MAX_MEDIA_BYTES => {
                eprintln!(
                    "Refusing non-regular or oversized media file {} ({} bytes)",
                    path.display(),
                    meta.len()
                );
                return None;
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("Failed to stat media file {}: {e}", path.display());
                return None;
            }
        }
        let mut data = Vec::new();
        {
            use std::io::Read;
            let read_result = std::fs::File::open(path)
                .and_then(|mut f| f.by_ref().take(MAX_MEDIA_BYTES + 1).read_to_end(&mut data));
            if let Err(e) = read_result {
                eprintln!("Failed to read media file {}: {e}", path.display());
                return None;
            }
        }
        if data.len() as u64 > MAX_MEDIA_BYTES {
            eprintln!("Refusing oversized media file {}", path.display());
            return None;
        }
        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_owned());
        let attachment = {
            let Some(storage) = &mut self.storage else {
                return None;
            };
            match storage.add_attachment(&filename, mime, &data) {
                Ok(attachment) => attachment,
                Err(e) => {
                    eprintln!("Failed to store media file: {e}");
                    return None;
                }
            }
        };
        // Hand the bytes we already have straight to the decoder;
        // `refresh_media_cache` would otherwise re-read them from
        // SQLite before the new media can appear.
        if kind == BlockKind::Image
            && let Some(renderer) = &mut self.renderer
            && let Some(storage) = &self.storage
        {
            renderer.queue_media_bytes(
                attachment.id.clone(),
                filename,
                data,
                storage.db_path().to_path_buf(),
            );
        }
        Some((kind, attachment.id))
    }

    pub(crate) fn handle_media_file(&mut self, path: PathBuf) {
        let Some((kind, attachment_id)) = self.ingest_media_path(&path) else {
            return;
        };
        self.doc.insert_media_block(kind, attachment_id);
        self.refresh_media_cache();
        self.desired_column = None;
        self.request_redraw();
    }

    pub(crate) fn open_file_dialog(&mut self) {
        let Some(path) = pick_file_dialog("Open templnote document", Some(PickFilter::Documents))
        else {
            return;
        };
        let is_templ = path.extension().is_some_and(|ext| ext == "templ");
        let db_path = if is_templ {
            resolve_workspace_db(&path)
        } else {
            let dest_dir = default_library_dir();
            match import_markdown_file(&path, &dest_dir) {
                Ok(templ_path) => templ_path,
                Err(e) => {
                    eprintln!("Failed to import {}: {e}", path.display());
                    return;
                }
            }
        };
        if self.open_storage_at(db_path) {
            self.request_redraw();
        }
    }

    pub(crate) fn insert_media_via_dialog(&mut self) {
        if let Some(path) = pick_file_dialog("Insert Media", None) {
            self.handle_media_file(path);
        }
    }
}

#[cfg(test)]
mod trim_tests {
    use super::transparent_trim;

    #[test]
    fn trim_finds_content_bounds() {
        // 8x6 image, opaque content only in x 2..6, y 1..5.
        let mut img = image::RgbaImage::new(8, 6);
        for y in 1..5 {
            for x in 2..6 {
                img.put_pixel(x, y, image::Rgba([200, 100, 50, 255]));
            }
        }
        // Faint alpha at the old border does not count as content.
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 8]));
        // Semi-transparent edge-ramp pixels (alpha 200) are also
        // excluded — they stretch into dark strips at band edges.
        img.put_pixel(1, 2, image::Rgba([0, 0, 0, 200]));
        assert_eq!(transparent_trim(&img), [0.25, 1.0 / 6.0, 0.75, 5.0 / 6.0]);
        // Fully opaque -> full rect.
        let full = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        assert_eq!(transparent_trim(&full), [0.0, 0.0, 1.0, 1.0]);
        // Fully transparent -> full rect (fallback, no trim).
        let empty = image::RgbaImage::new(4, 4);
        assert_eq!(transparent_trim(&empty), [0.0, 0.0, 1.0, 1.0]);
    }
}

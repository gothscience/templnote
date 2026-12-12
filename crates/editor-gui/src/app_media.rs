//! Media blocks: ingesting files, audio/video playback.

use super::*;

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
        // Attachments referenced by the current page (everything else
        // is pruned from the renderer below).
        let mut keep: HashSet<String> = HashSet::new();
        for block in self.doc.blocks() {
            if let Some(att_id) = &block.attachment_id {
                keep.insert(att_id.clone());
            }
        }
        // Stream attachments one at a time: fetch, hand to the
        // renderer (whose pending-bytes budget then applies),
        // drop the blob, repeat. Collecting them all first held
        // the sum of every blob in RAM on page open, bypassing
        // the renderer's 128 MiB pending budget entirely.
        if let Some(renderer) = &mut self.renderer {
            renderer.prune_media(&keep);
        }
        let mut seen: HashSet<String> = HashSet::new();
        for block in self.doc.blocks() {
            let Some(att_id) = &block.attachment_id else {
                continue;
            };
            if !seen.insert(att_id.clone()) {
                continue;
            }
            // Already decoded/queued: only the label may be missing,
            // and that never requires reading the blob.
            let (has_media, has_label) = self.renderer.as_ref().map_or((false, false), |r| {
                (r.has_media(att_id), r.has_media_label(att_id))
            });
            if has_media {
                if !has_label
                    && let Ok(Some((filename, _mime))) = storage.get_attachment_info(att_id)
                    && let Some(renderer) = &mut self.renderer
                {
                    renderer.set_media_label(att_id, &filename);
                }
                continue;
            }
            if block.kind == BlockKind::Image {
                if let Ok(Some(data)) = storage.get_attachment(att_id)
                    && let Some(renderer) = &mut self.renderer
                {
                    renderer.set_media_bytes(att_id.clone(), data.filename.clone(), data.data);
                }
            } else if let Ok(Some((filename, _mime))) = storage.get_attachment_info(att_id)
                && let Some(renderer) = &mut self.renderer
            {
                // Labels only: never read full blobs for non-image
                // attachments just to learn their filenames.
                renderer.set_media_label(att_id, &filename);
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
        let Some(temp_path) =
            stage_temp_file(&format!("templnote-video-{}", safe(attachment_id)), &extension, &data)
        else {
            eprintln!("Failed to stage video file");
            return;
        };
        let (width, height) = probe_video_dimensions(&temp_path);
        let mut child = match Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-i"])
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
                    && p.paused_since
                        .is_some_and(|t| now.duration_since(t) >= std::time::Duration::from_secs(10))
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
        let safe_name: String = data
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
        let Some(path) = stage_temp_file(&format!("templnote-open-{safe_name}"), "", &data.data)
        else {
            return;
        };
        self.last_external_temp = Some(path.clone());
        if let Err(e) = Command::new("xdg-open").arg(&path).spawn() {
            eprintln!("Failed to open attachment externally: {e}");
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
        let Some(storage) = &mut self.storage else {
            return None;
        };
        let attachment = match storage.add_attachment(&filename, mime, &data) {
            Ok(attachment) => attachment,
            Err(e) => {
                eprintln!("Failed to store media file: {e}");
                return None;
            }
        };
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
        let Some(path) = pick_file_dialog(
            "Open Templnote Document",
            Some("Templnote documents (*.templ *.md *.markdown *.txt)"),
        ) else {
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

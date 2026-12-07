//! Media blocks: ingesting files, audio/video playback.

use super::*;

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
        let mut labels: Vec<(String, String)> = Vec::new();
        let mut images: Vec<(String, String, Vec<u8>)> = Vec::new();
        for block in self.doc.blocks() {
            let Some(att_id) = &block.attachment_id else {
                continue;
            };
            // Already decoded/queued: only the label may be missing,
            // and that never requires reading the blob.
            let (has_media, has_label) = self.renderer.as_ref().map_or((false, false), |r| {
                (r.has_media(att_id), r.has_media_label(att_id))
            });
            if has_media {
                if !has_label
                    && let Ok(Some((filename, _mime))) = storage.get_attachment_info(att_id)
                {
                    labels.push((att_id.clone(), filename));
                }
                continue;
            }
            if let Ok(Some(data)) = storage.get_attachment(att_id) {
                labels.push((att_id.clone(), data.filename.clone()));
                if block.kind == BlockKind::Image {
                    images.push((att_id.clone(), data.filename.clone(), data.data));
                }
            }
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.prune_media(&keep);
            for (id, filename, data) in images {
                renderer.set_media_bytes(id, filename, data);
            }
            for (id, filename) in labels {
                renderer.set_media_label(&id, &filename);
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
        let extension = Path::new(&filename)
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_else(|| ".media".to_owned());
        let temp_path =
            std::env::temp_dir().join(format!("templnote-video-{attachment_id}{extension}"));
        if let Err(e) = std::fs::write(&temp_path, &data) {
            eprintln!("Failed to stage video file: {e}");
            return;
        }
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
            let _ = child.wait();
        });
        self.videos.insert(
            attachment_id.to_owned(),
            VideoPlayer {
                receiver,
                frame: None,
                playing: true,
                temp_path,
            },
        );
        if self.video_deadline.is_none() {
            self.video_deadline = Some(Instant::now());
        }
    }

    pub(crate) fn poll_videos(&mut self) {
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
            .map(|c| {
                if c.is_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = std::env::temp_dir().join(format!("templnote-open-{safe_name}"));
        if std::fs::write(&path, &data.data).is_err() {
            return;
        }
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
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) => {
                eprintln!("Failed to read media file {}: {e}", path.display());
                return None;
            }
        };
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

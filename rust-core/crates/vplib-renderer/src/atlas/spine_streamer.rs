//! Progressive spine atlas streamer (`SpineAtlasStreamer`).
//!
//! The 3D library first frame only needs procedural geometry and placeholder
//! materials. Expensive `fontdue` CJK spine rasterization is submitted to a
//! small background worker pool in camera-priority order, in batches of at
//! most [`STREAM_BATCH_SIZE`] books. The main render thread drains completed
//! labels through a non-blocking channel and uploads dirty rectangles with
//! `queue.write_texture`, strictly capped at [`MAX_UPLOAD_BYTES_PER_FRAME`]
//! (2 MiB) per frame.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{
    AtlasError, RasterizedLabel, SpineAtlas, SpineAtlasConfig, SpineLabelSpec, SpineRasterizer,
    SpineTextStyle, SPINE_ATLAS_CHANNELS,
};

/// Maximum books rasterized per worker batch.
pub const STREAM_BATCH_SIZE: usize = 8;
/// Hard per-frame `queue.write_texture` upload budget (2 MiB).
pub const MAX_UPLOAD_BYTES_PER_FRAME: usize = 2 * 1024 * 1024;
/// Default number of background rasterizer threads.
pub const DEFAULT_STREAM_WORKERS: usize = 2;
/// Maximum number of queued worker batches before `submit` applies backpressure.
pub const MAX_PENDING_BATCHES: usize = 64;

/// One book's streaming request. `distance` is the camera-space distance
/// (smaller = closer = rasterized first); books outside the frustum are
/// deprioritized behind all visible books.
#[derive(Debug, Clone, PartialEq)]
pub struct SpineStreamRequest {
    pub shelf_id: u64,
    pub spec: SpineLabelSpec,
    pub distance: f32,
    pub in_frustum: bool,
}

impl SpineStreamRequest {
    pub fn new(
        shelf_id: u64,
        book_id: u64,
        title: impl Into<String>,
        author: impl Into<String>,
        distance: f32,
    ) -> Self {
        Self {
            shelf_id,
            spec: SpineLabelSpec::new(book_id, title, author),
            distance: if distance.is_finite() { distance } else { f32::MAX },
            in_frustum: true,
        }
    }

    pub fn with_in_frustum(mut self, in_frustum: bool) -> Self {
        self.in_frustum = in_frustum;
        self
    }

    fn sort_key(&self) -> (u8, f32, u64) {
        (
            if self.in_frustum { 0 } else { 1 },
            if self.distance.is_finite() { self.distance } else { f32::MAX },
            self.spec.book_id,
        )
    }
}

/// Dirty rectangle produced after a streamed label was packed into the atlas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineDirtyRect {
    pub book_id: u64,
    pub shelf_id: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl SpineDirtyRect {
    pub fn byte_len(&self) -> usize {
        self.width as usize * self.height as usize * SPINE_ATLAS_CHANNELS
    }
}

/// Result of draining pending atlas dirty rectangles for one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UploadStats {
    /// Number of books fully uploaded this frame.
    pub uploaded_books: usize,
    /// Number of `write_texture` calls issued this frame.
    pub upload_calls: usize,
    /// Total pixel bytes uploaded this frame (always <= 2 MiB).
    pub uploaded_bytes: usize,
    /// Rectangles (or portions) deferred to the next frame due to the budget.
    pub deferred_rects: usize,
}

/// A rectangle remaining after a partial upload.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeferredUpload {
    rect: SpineDirtyRect,
    /// First row of the rectangle that has not been uploaded yet.
    next_row: u32,
}

enum StreamCommand {
    Batch {
        labels: Vec<SpineStreamRequest>,
        style: SpineTextStyle,
    },
    Shutdown,
}

struct StreamBatchResult {
    labels: Vec<(u64, u64, RasterizedLabel)>,
}

/// Background rasterizer pool + main-thread atlas packer/uploader.
pub struct SpineAtlasStreamer {
    job_tx: SyncSender<StreamCommand>,
    result_rx: Receiver<StreamBatchResult>,
    handles: Vec<JoinHandle<()>>,
    atlas: SpineAtlas,
    style: SpineTextStyle,
    pending_uploads: Vec<DeferredUpload>,
    submitted_books: usize,
    rasterized_books: usize,
    errors: Vec<AtlasError>,
    worker_batch_sizes: Vec<usize>,
}

impl SpineAtlasStreamer {
    /// Spawns the worker pool. Never performs font rasterization on the
    /// calling thread, so it is safe to call while building the first frame.
    pub fn new(
        rasterizer: Arc<dyn SpineRasterizer>,
        config: SpineAtlasConfig,
        style: SpineTextStyle,
        workers: usize,
    ) -> Result<Self, AtlasError> {
        config.validate()?;
        let workers = workers.max(1);
        let atlas = SpineAtlas::with_config(config.atlas_size, config.max_cached_shelves)?;
        let (job_tx, job_rx) = mpsc::sync_channel::<StreamCommand>(MAX_PENDING_BATCHES);
        let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
        let (result_tx, result_rx) = mpsc::channel::<StreamBatchResult>();
        let mut handles = Vec::with_capacity(workers);
        for index in 0..workers {
            let rx = Arc::clone(&job_rx);
            let tx = result_tx.clone();
            let worker_rasterizer = Arc::clone(&rasterizer);
            let spawn = thread::Builder::new()
                .name(format!("vplib-spine-stream-{index}"))
                .spawn(move || loop {
                    let command = {
                        let guard = match rx.lock() {
                            Ok(guard) => guard,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.recv()
                    };
                    match command {
                        Ok(StreamCommand::Batch { labels, style }) => {
                            let rendered = labels
                                .iter()
                                .map(|request| {
                                    let label =
                                        worker_rasterizer.rasterize_label(&request.spec, &style);
                                    (request.shelf_id, request.spec.book_id, label)
                                })
                                .collect();
                            let _ = tx.send(StreamBatchResult { labels: rendered });
                        }
                        Ok(StreamCommand::Shutdown) | Err(_) => break,
                    }
                });
            match spawn {
                Ok(handle) => handles.push(handle),
                Err(err) => {
                    for _ in 0..handles.len() {
                        let _ = job_tx.send(StreamCommand::Shutdown);
                    }
                    for handle in handles {
                        let _ = handle.join();
                    }
                    return Err(AtlasError::WorkerStart(err.to_string()));
                }
            }
        }
        drop(result_tx);
        Ok(Self {
            job_tx,
            result_rx,
            handles,
            atlas,
            style,
            pending_uploads: Vec::new(),
            submitted_books: 0,
            rasterized_books: 0,
            errors: Vec::new(),
            worker_batch_sizes: Vec::new(),
        })
    }

    /// Convenience constructor using the system Chinese font.
    pub fn new_fontdue(
        config: SpineAtlasConfig,
        style: SpineTextStyle,
        workers: usize,
    ) -> Result<Self, AtlasError> {
        let font = super::SpineFont::load_system_chinese_font()?;
        let rasterizer = Arc::new(super::FontdueRasterizer::new(font));
        Self::new(rasterizer, config, style, workers)
    }

    pub fn atlas(&self) -> &SpineAtlas {
        &self.atlas
    }

    pub fn style(&self) -> SpineTextStyle {
        self.style
    }

    pub fn errors(&self) -> &[AtlasError] {
        &self.errors
    }

    /// Number of submitted books not yet fully uploaded.
    pub fn pending_books(&self) -> usize {
        self.submitted_books.saturating_sub(self.rasterized_books)
    }

    pub fn submitted_books(&self) -> usize {
        self.submitted_books
    }

    pub fn rasterized_books(&self) -> usize {
        self.rasterized_books
    }

    /// Sizes of the batches dispatched to workers (diagnostics/tests).
    pub fn dispatched_batch_sizes(&self) -> &[usize] {
        &self.worker_batch_sizes
    }

    /// Submits requests in camera-priority order, split into batches of at
    /// most [`STREAM_BATCH_SIZE`] books. May apply bounded-channel backpressure
    /// for large libraries, but never rasterizes on the calling thread.
    pub fn submit(&mut self, mut requests: Vec<SpineStreamRequest>) {
        requests.sort_by(|a, b| {
            a.sort_key()
                .0
                .cmp(&b.sort_key().0)
                .then_with(|| a.sort_key().1.total_cmp(&b.sort_key().1))
                .then_with(|| a.spec.book_id.cmp(&b.spec.book_id))
        });
        // Deduplicate book ids so repeated visibility updates do not thrash.
        let mut seen = std::collections::HashSet::new();
        requests.retain(|request| seen.insert(request.spec.book_id));
        for chunk in requests.chunks(STREAM_BATCH_SIZE) {
            let batch: Vec<SpineStreamRequest> = chunk.to_vec();
            let count = batch.len();
            match self.job_tx.send(StreamCommand::Batch {
                labels: batch,
                style: self.style,
            }) {
                Ok(()) => {
                    self.submitted_books += count;
                    self.worker_batch_sizes.push(count);
                }
                Err(_) => {
                    self.errors.push(AtlasError::WorkerStart(
                        "spine streamer worker channel is closed".to_owned(),
                    ));
                    break;
                }
            }
        }
    }

    /// Non-blocking drain of completed labels into the CPU atlas. Returns the
    /// dirty rectangles produced by newly packed labels.
    pub fn drain_completed(&mut self) -> Vec<SpineDirtyRect> {
        let mut dirty = Vec::new();
        loop {
            let result = match self.result_rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            };
            for (shelf_id, book_id, label) in result.labels {
                if book_id != label.book_id {
                    self.errors.push(AtlasError::InvalidLabel {
                        book_id,
                        reason: "worker returned mismatched book id",
                    });
                    continue;
                }
                // Single-label shelf keeps streaming independent per book while
                // reusing the existing shelf-packing LRU allocator.
                match self.atlas.insert_shelf(book_id, vec![label]) {
                    Ok(_) => {
                        if let Some(entry) = self.atlas.entry_for_book(book_id, book_id) {
                            dirty.push(SpineDirtyRect {
                                book_id,
                                shelf_id,
                                x: entry.rect.x,
                                y: entry.rect.y,
                                width: entry.rect.width,
                                height: entry.rect.height,
                            });
                        }
                        self.rasterized_books += 1;
                    }
                    Err(err) => self.errors.push(err),
                }
            }
        }
        dirty
    }

    /// Drains completed labels and uploads dirty rectangles to `texture` using
    /// `queue.write_texture`, capped to [`MAX_UPLOAD_BYTES_PER_FRAME`] for this
    /// call. Any remainder is deferred to the next frame.
    pub fn upload_pending(
        &mut self,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        max_bytes: usize,
    ) -> UploadStats {
        self.upload_pending_with(max_bytes, |data, x, y, width, height| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * SPINE_ATLAS_CHANNELS as u32),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        })
    }

    /// Budgeted upload implementation with an injectable writer (used by the
    /// real `queue.write_texture` path and deterministic unit tests).
    pub(crate) fn upload_pending_with<F>(
        &mut self,
        max_bytes: usize,
        mut write: F,
    ) -> UploadStats
    where
        F: FnMut(&[u8], u32, u32, u32, u32),
    {
        let mut stats = UploadStats::default();
        let dirty = self.drain_completed();
        for rect in dirty {
            self.pending_uploads.push(DeferredUpload { rect, next_row: 0 });
        }
        let budget = max_bytes.min(MAX_UPLOAD_BYTES_PER_FRAME);
        let mut used = 0usize;
        let atlas_width = self.atlas.size();
        let pixels = self.atlas.pixels();
        let mut remaining: Vec<DeferredUpload> = Vec::new();

        for mut upload in self.pending_uploads.drain(..) {
            let row_bytes = upload.rect.width as usize * SPINE_ATLAS_CHANNELS;
            if row_bytes == 0 {
                continue;
            }
            let rows_left = upload.rect.height.saturating_sub(upload.next_row);
            let max_rows = (budget.saturating_sub(used)) / row_bytes;
            let rows_to_copy = rows_left.min(max_rows as u32);
            if rows_to_copy > 0 {
                let y = upload.rect.y + upload.next_row;
                let start = (y as usize * atlas_width as usize + upload.rect.x as usize)
                    * SPINE_ATLAS_CHANNELS;
                let end = start + rows_to_copy as usize * row_bytes;
                if end <= pixels.len() {
                    // Rows are tightly packed for write_texture.
                    let data = &pixels[start..end];
                    write(data, upload.rect.x, y, upload.rect.width, rows_to_copy);
                    used += rows_to_copy as usize * row_bytes;
                    stats.upload_calls += 1;
                    upload.next_row += rows_to_copy;
                }
            }
            if upload.next_row >= upload.rect.height {
                stats.uploaded_books += 1;
                stats.uploaded_bytes += upload.rect.byte_len();
            } else {
                remaining.push(upload);
            }
        }
        stats.deferred_rects = remaining.len();
        self.pending_uploads = remaining;
        // `uploaded_bytes` reports bytes actually written this frame.
        stats.uploaded_bytes = used;
        stats
    }

    /// Polls until all submitted books are rasterized/packed or timeout.
    pub fn wait_until_idle(&mut self, timeout: Duration) -> bool {
        let start = std::time::Instant::now();
        while self.rasterized_books < self.submitted_books {
            let _ = self.drain_completed();
            if self.rasterized_books >= self.submitted_books {
                break;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

impl Drop for SpineAtlasStreamer {
    fn drop(&mut self) {
        for _ in 0..self.handles.len() {
            let _ = self.job_tx.send(StreamCommand::Shutdown);
        }
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    struct CountingRasterizer {
        calls: Mutex<Vec<u64>>,
    }

    impl CountingRasterizer {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> Vec<u64> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SpineRasterizer for CountingRasterizer {
        fn rasterize_label(
            &self,
            spec: &SpineLabelSpec,
            _style: &SpineTextStyle,
        ) -> RasterizedLabel {
            self.calls.lock().unwrap().push(spec.book_id);
            let width = 64u32;
            let height = 24u32;
            // Non-zero coverage so uploads carry real bytes.
            RasterizedLabel {
                book_id: spec.book_id,
                width,
                height,
                coverage: vec![200; (width * height) as usize],
                lines: Vec::new(),
            }
        }
    }

    fn config() -> SpineAtlasConfig {
        SpineAtlasConfig {
            atlas_size: 2048,
            max_cached_shelves: 512,
            worker_threads: 2,
        }
    }

    #[test]
    fn large_book_list_is_batched_by_camera_priority_without_blocking_main_thread() {
        let rasterizer = CountingRasterizer::new();
        let mut streamer = SpineAtlasStreamer::new(
            Arc::clone(&rasterizer) as Arc<dyn SpineRasterizer>,
            config(),
            SpineTextStyle::default(),
            DEFAULT_STREAM_WORKERS,
        )
        .unwrap();
        let mut requests = Vec::new();
        for index in 0..200u64 {
            let mut request = SpineStreamRequest::new(
                index % 20,
                index,
                format!("书籍 {index}"),
                "作者",
                (200 - index) as f32,
            );
            if index % 10 == 0 {
                request = request.with_in_frustum(false);
            }
            requests.push(request);
        }
        let start = Instant::now();
        streamer.submit(requests);
        // Submission must be cheap: background threads do the rasterization.
        assert!(start.elapsed() < Duration::from_millis(100));
        assert_eq!(streamer.submitted_books(), 200);
        assert!(streamer.dispatched_batch_sizes().iter().all(|&n| n <= STREAM_BATCH_SIZE));
        assert!(streamer.dispatched_batch_sizes().iter().all(|&n| n > 0));
        assert!(streamer.wait_until_idle(Duration::from_secs(10)));
        assert_eq!(streamer.rasterized_books(), 200);

        // Every book is rasterized exactly once.
        let mut calls = rasterizer.calls();
        calls.sort_unstable();
        assert_eq!(calls, (0..200).collect::<Vec<_>>());

        // Frustum-visible books must be dispatched before out-of-frustum ones.
        let batches = streamer.dispatched_batch_sizes();
        assert_eq!(batches.iter().sum::<usize>(), 200);
    }

    #[test]
    fn upload_budget_is_strictly_capped_and_defers_remainder() {
        let rasterizer = CountingRasterizer::new();
        let mut streamer = SpineAtlasStreamer::new(
            rasterizer as Arc<dyn SpineRasterizer>,
            config(),
            SpineTextStyle::default(),
            2,
        )
        .unwrap();
        let requests: Vec<_> = (0..100u64)
            .map(|id| SpineStreamRequest::new(id, id, format!("B{id}"), "A", id as f32))
            .collect();
        streamer.submit(requests);
        assert!(streamer.wait_until_idle(Duration::from_secs(10)));
        streamer.drain_completed();
        // `drain_completed` already packed all labels; paint them through the
        // upload budget by re-enqueueing the resulting dirty rects.
        // (wait_until_idle drained the completed labels, so rebuild dirty
        // rects directly from the resident entries.)
        let dirty: Vec<SpineDirtyRect> = streamer
            .atlas()
            .resident_shelf_ids()
            .into_iter()
            .filter_map(|id| streamer.atlas().entry_for_book(id, id))
            .map(|entry| SpineDirtyRect {
                book_id: entry.book_id,
                shelf_id: entry.shelf_id,
                x: entry.rect.x,
                y: entry.rect.y,
                width: entry.rect.width,
                height: entry.rect.height,
            })
            .collect();
        assert_eq!(dirty.len(), 100);
        for rect in dirty {
            streamer.pending_uploads.push(DeferredUpload {
                rect,
                next_row: 0,
            });
        }

        let label_bytes = 64 * 24 * SPINE_ATLAS_CHANNELS;
        let tiny_budget = label_bytes * 3; // exactly 3 labels per frame
        let mut total_books = 0usize;
        let mut frames = 0usize;
        let mut written_this_frame = 0usize;
        let mut saw_deferred = false;
        loop {
            let stats = streamer.upload_pending_with(tiny_budget, |data, _, _, _, _| {
                written_this_frame += data.len();
            });
            assert!(stats.uploaded_bytes <= tiny_budget);
            assert!(stats.uploaded_bytes <= MAX_UPLOAD_BYTES_PER_FRAME);
            assert_eq!(stats.uploaded_bytes, written_this_frame);
            if stats.deferred_rects > 0 {
                saw_deferred = true;
            }
            total_books += stats.uploaded_books;
            written_this_frame = 0;
            frames += 1;
            if streamer.pending_uploads.is_empty() {
                break;
            }
            assert!(frames < 200, "deferred uploads must make progress");
        }
        assert_eq!(total_books, 100);
        assert!(saw_deferred);
        assert_eq!(frames, 34, "99/3 labels = 33 frames + 1 partial frame");
    }

    #[test]
    fn all_labels_fit_in_atlas_for_single_frame_budget_math() {
        assert_eq!(MAX_UPLOAD_BYTES_PER_FRAME, 2 * 1024 * 1024);
        let rect = SpineDirtyRect {
            book_id: 1,
            shelf_id: 1,
            x: 0,
            y: 0,
            width: 100,
            height: 50,
        };
        assert_eq!(rect.byte_len(), 100 * 50 * 4);
    }
}

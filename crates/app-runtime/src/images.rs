//! Thumbnails (spec §6): exact-size requests, separate bounds for downloads, decodes and
//! cache writes, a capped memory LRU and a disk cache. Shared pixel buffers cross threads
//! without copying on delivery.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{Semaphore, oneshot};
use tokio::time::Instant;

pub const MEMORY_CAP_BYTES: usize = 64 * 1024 * 1024;
pub const DISK_CAP_BYTES: u64 = 300 * 1024 * 1024;
pub const MAX_DOWNLOAD: usize = 5 * 1024 * 1024;
pub const MAX_DIMENSION: u32 = 4096;
/// Concurrent network downloads; a slot is held while bytes are fetched and until a
/// decoder takes them, which bounds downloaded-but-undecoded bytes to
/// `DOWNLOADS * MAX_DOWNLOAD`.
pub const DOWNLOADS: usize = 4;
/// Concurrent disk reads and decodes on the blocking pool.
pub const DECODERS: usize = 4;
/// Concurrent cache writes and prunes; persistence runs after delivery.
pub const PERSISTERS: usize = 1;
/// Downloaded bytes awaiting their cache write; beyond this an image is not persisted.
const PENDING_WRITE_BYTES: usize = 16 * 1024 * 1024;
const MAX_FAILED: usize = 10_000;
/// Network errors, timeouts and server errors may clear up soon.
const TRANSIENT_FAILURE: Duration = Duration::from_secs(60);
/// Missing, oversized or undecodable artwork is unlikely to change within a session.
const PERMANENT_FAILURE: Duration = Duration::from_secs(30 * 60);

/// A requester's stake in an image. A queued download is dropped before it takes a
/// network slot once every requester's owner is gone. The default is unconditional.
#[derive(Clone, Default)]
pub struct Interest(Option<Weak<()>>);

impl Interest {
    pub fn of(owner: &Arc<()>) -> Self {
        Self(Some(Arc::downgrade(owner)))
    }

    fn alive(&self) -> bool {
        self.0.as_ref().is_none_or(|owner| owner.strong_count() > 0)
    }
}

/// Live requesters per download key, so coalesced callers keep a shared download wanted.
#[derive(Default)]
struct Claims {
    next: u64,
    by_key: HashMap<String, Vec<(u64, Interest)>>,
}

fn wanted(claims: &Mutex<Claims>, key: &str) -> bool {
    claims
        .lock()
        .unwrap()
        .by_key
        .get(key)
        .is_some_and(|claims| claims.iter().any(|(_, interest)| interest.alive()))
}

struct Claim {
    claims: Arc<Mutex<Claims>>,
    key: String,
    id: u64,
}

impl Claim {
    fn new(claims: &Arc<Mutex<Claims>>, key: &str, interest: Interest) -> Self {
        let mut all = claims.lock().unwrap();
        all.next += 1;
        let id = all.next;
        all.by_key
            .entry(key.to_owned())
            .or_default()
            .push((id, interest));
        Self {
            claims: claims.clone(),
            key: key.to_owned(),
            id,
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut all = self.claims.lock().unwrap();
        if let Some(claims) = all.by_key.get_mut(&self.key) {
            claims.retain(|(id, _)| *id != self.id);
            if claims.is_empty() {
                all.by_key.remove(&self.key);
            }
        }
    }
}

/// A counting gate that hands a freed slot to the newest waiter still wanted (LIFO):
/// the most recent requests are the ones on screen. Unwanted waiters are dropped.
struct Gate {
    cap: usize,
    state: Mutex<GateState>,
}

#[derive(Default)]
struct GateState {
    active: usize,
    waiting: Vec<GateWaiter>,
}

struct GateWaiter {
    ready: oneshot::Sender<GatePermit>,
    wanted: Box<dyn Fn() -> bool + Send>,
}

/// A held slot; None only once it has been released.
struct GatePermit(Option<Arc<Gate>>);

impl Drop for GatePermit {
    fn drop(&mut self) {
        let Some(gate) = self.0.take() else { return };
        let mut state = gate.state.lock().unwrap();
        let mut slot = GatePermit(Some(gate.clone()));
        while let Some(waiter) = state.waiting.pop() {
            if !(waiter.wanted)() {
                // Dropping the sender tells that waiter it was withdrawn.
                continue;
            }
            match waiter.ready.send(slot) {
                Ok(()) => return,
                Err(returned) => slot = returned,
            }
        }
        // Nobody took the slot: release its gate reference without handing it on again.
        slot.0 = None;
        state.active -= 1;
    }
}

impl Gate {
    fn new(cap: usize) -> Arc<Self> {
        Arc::new(Self {
            cap,
            state: Mutex::default(),
        })
    }

    /// A slot, or None when the waiter became unwanted before one freed up.
    async fn acquire(
        self: &Arc<Self>,
        wanted: impl Fn() -> bool + Send + 'static,
    ) -> Option<GatePermit> {
        let ready = {
            let mut state = self.state.lock().unwrap();
            if state.active < self.cap {
                state.active += 1;
                return Some(GatePermit(Some(self.clone())));
            }
            let (ready, slot) = oneshot::channel();
            state.waiting.push(GateWaiter {
                ready,
                wanted: Box::new(wanted),
            });
            slot
        };
        // A slot sent to a cancelled waiter is dropped with the channel and handed on.
        ready.await.ok()
    }
}

/// Cache writes that are queued or running, bounded by their total size.
#[derive(Default)]
struct Writes {
    bytes: AtomicUsize,
    jobs: AtomicUsize,
}

struct PendingWrite {
    writes: Arc<Writes>,
    size: usize,
}

impl PendingWrite {
    fn reserve(writes: &Arc<Writes>, size: usize) -> Option<Self> {
        writes
            .bytes
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |bytes| {
                (bytes + size <= PENDING_WRITE_BYTES).then_some(bytes + size)
            })
            .ok()?;
        writes.jobs.fetch_add(1, Ordering::SeqCst);
        Some(Self {
            writes: writes.clone(),
            size,
        })
    }
}

impl Drop for PendingWrite {
    fn drop(&mut self) {
        self.writes.bytes.fetch_sub(self.size, Ordering::SeqCst);
        self.writes.jobs.fetch_sub(1, Ordering::SeqCst);
    }
}

enum Outcome {
    Loaded(Loaded),
    /// Not fetched for this long; the expiry depends on whether the error may clear up.
    Failed(Duration),
    /// Every requester left before the download started; nothing is remembered.
    Withdrawn,
}

fn failure_ttl(error: &FetchError) -> Duration {
    match error {
        FetchError::Network => TRANSIENT_FAILURE,
        FetchError::Status(status) if *status >= 500 || matches!(status, 408 | 429) => {
            TRANSIENT_FAILURE
        }
        FetchError::Status(_) | FetchError::TooLarge => PERMANENT_FAILURE,
    }
}

fn millis(elapsed: Duration) -> u64 {
    elapsed.as_millis().try_into().unwrap_or(u64::MAX)
}

/// Immutable, tightly packed row-major RGBA8 bytes, with straight (unpremultiplied) alpha.
/// Clones share the pixel allocation; renderer conversion belongs to the frontend.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
    pub accent: Option<u32>,
}

impl Decoded {
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            accent: crate::artwork_accent::artwork_accent(rgba, width, height),
            rgba: Arc::from(rgba),
        }
    }
}

impl PartialEq for Decoded {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.accent == other.accent
            && self.rgba.as_ref() == other.rgba.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Status(u16),
    TooLarge,
    Network,
}

pub trait Fetch: Send + Sync + 'static {
    fn get(&self, url: &str) -> impl Future<Output = Result<Vec<u8>, FetchError>> + Send;
}

pub use ytm_core::thumbnail::sized_url;

/// Decodes with limits, center-crops to the box, and resizes to exactly `w × h`.
pub fn decode(bytes: &[u8], w: u32, h: u32, radius: f32) -> Option<Decoded> {
    if !(1..=MAX_DIMENSION).contains(&w) || !(1..=MAX_DIMENSION).contains(&h) {
        return None;
    }
    if !radius.is_finite() {
        return None;
    }
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let (sw, sh) = (img.width(), img.height());
    let (cw, ch) = if u64::from(sw) * u64::from(h) > u64::from(sh) * u64::from(w) {
        (
            (u64::from(sh) * u64::from(w) / u64::from(h)).max(1) as u32,
            sh,
        )
    } else {
        (
            sw,
            (u64::from(sw) * u64::from(h) / u64::from(w)).max(1) as u32,
        )
    };
    // Crop before resizing so extreme aspect ratios cannot enlarge the intermediate.
    let mut rgba = img
        .crop_imm((sw - cw) / 2, (sh - ch) / 2, cw, ch)
        .resize_exact(w, h, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let accent = crate::artwork_accent::artwork_accent(rgba.as_raw(), w, h);
    // Extract before masking: even a corner-only accent must match unrounded artwork.
    let radius = radius.clamp(0., w.min(h) as f32 / 2.);
    let pixels = rgba.as_mut();
    for y in 0..radius.ceil() as u32 {
        for x in 0..radius.ceil() as u32 {
            let coverage = (radius + 0.5
                - (radius - x as f32 - 0.5).hypot(radius - y as f32 - 0.5))
            .clamp(0., 1.);
            for (x, y) in [
                (x, y),
                (w - 1 - x, y),
                (x, h - 1 - y),
                (w - 1 - x, h - 1 - y),
            ] {
                let alpha = &mut pixels[((y * w + x) * 4 + 3) as usize];
                *alpha = (f32::from(*alpha) * coverage).round() as u8;
            }
        }
    }
    Some(Decoded {
        width: w,
        height: h,
        rgba: rgba.into_raw().into(),
        accent,
    })
}

/// FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
fn url_hash(url: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn file_key(url: &str) -> String {
    format!("{:016x}.img", url_hash(url))
}

pub struct Lru {
    cap: usize,
    bytes: usize,
    tick: u64,
    entries: HashMap<String, (Decoded, u64)>,
}

impl Lru {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            bytes: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn get(&mut self, key: &str) -> Option<Decoded> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|(d, used)| {
            *used = tick;
            d.clone()
        })
    }

    pub fn put(&mut self, key: String, image: Decoded) {
        let size = image.rgba.as_ref().len();
        if size > self.cap {
            return;
        }
        if let Some((old, _)) = self.entries.remove(&key) {
            self.bytes -= old.rgba.as_ref().len();
        }
        while self.bytes + size > self.cap {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((d, _)) = self.entries.remove(&oldest) {
                self.bytes -= d.rgba.as_ref().len();
            }
        }
        self.tick += 1;
        self.bytes += size;
        self.entries.insert(key, (image, self.tick));
    }
}

#[derive(Clone)]
struct Loaded {
    bytes: Arc<Vec<u8>>,
    image: Decoded,
    radius: f32,
}

/// What a coalesced request receives from the request doing the work.
#[derive(Clone)]
enum Shared<T> {
    Ready(T),
    Failed,
    /// Every requester the leader knew of had left before it downloaded. A requester that
    /// joined meanwhile and is still wanted retries instead of getting nothing.
    Withdrawn,
}

impl<T> Shared<T> {
    fn ready(self) -> Option<T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Failed | Self::Withdrawn => None,
        }
    }
}

type Inflight<T> = Mutex<HashMap<String, Vec<oneshot::Sender<Shared<T>>>>>;

struct InflightGuard<'a, T: Clone> {
    inflight: &'a Inflight<T>,
    key: Option<String>,
}

impl<T: Clone> InflightGuard<'_, T> {
    fn finish(&mut self, result: Shared<T>) {
        if let Some(key) = self.key.take() {
            for waiter in self
                .inflight
                .lock()
                .unwrap()
                .remove(&key)
                .unwrap_or_default()
            {
                let _ = waiter.send(result.clone());
            }
        }
    }
}

impl<T: Clone> Drop for InflightGuard<'_, T> {
    fn drop(&mut self) {
        self.finish(Shared::Failed);
    }
}

#[derive(Default)]
struct DiskState {
    bytes: AtomicU64,
    maintaining: AtomicBool,
    io: Mutex<()>,
}

impl DiskState {
    // Run only on the blocking pool; serialize accounting with writes.
    fn maintain(&self, dir: &Path, cap: u64) {
        if self.maintaining.swap(true, Ordering::SeqCst) {
            return;
        }
        let _io = self.io.lock().unwrap();
        match prune_disk(dir, cap) {
            Ok(bytes) => self.bytes.store(bytes, Ordering::SeqCst),
            Err(e) => tracing::debug!(kind = ?e.kind(), "image cache prune failed"),
        }
        self.maintaining.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
type BlockingHook = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Images<F: Fetch> {
    fetch: Arc<F>,
    disk: Option<PathBuf>,
    memory: Mutex<Lru>,
    /// Bounded negative cache: fetch URL -> retry instant.
    failed: Mutex<HashMap<String, Instant>>,
    inflight: Inflight<Loaded>,
    decoding: Inflight<Decoded>,
    claims: Arc<Mutex<Claims>>,
    downloads: Arc<Gate>,
    decoders: Arc<Semaphore>,
    persisters: Arc<Semaphore>,
    writes: Arc<Writes>,
    disk_cap: u64,
    disk_state: Arc<DiskState>,
    #[cfg(test)]
    blocking_hook: Option<BlockingHook>,
}

impl<F: Fetch> Images<F> {
    pub fn new(fetch: F, disk: Option<PathBuf>) -> Self {
        Self::with_disk_cap(fetch, disk, DISK_CAP_BYTES)
    }

    pub fn with_disk_cap(fetch: F, disk: Option<PathBuf>, cap: u64) -> Self {
        Self {
            fetch: Arc::new(fetch),
            disk,
            memory: Mutex::new(Lru::new(MEMORY_CAP_BYTES)),
            failed: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            decoding: Mutex::new(HashMap::new()),
            claims: Arc::default(),
            downloads: Gate::new(DOWNLOADS),
            decoders: Arc::new(Semaphore::new(DECODERS)),
            persisters: Arc::new(Semaphore::new(PERSISTERS)),
            writes: Arc::default(),
            disk_cap: cap,
            disk_state: Arc::new(DiskState::default()),
            #[cfg(test)]
            blocking_hook: None,
        }
    }

    /// The image at exactly `w × h` device pixels, or None (placeholder) on any failure,
    /// for an unconditional requester.
    pub async fn get(&self, url: &str, w: u32, h: u32, radius: f32) -> Option<Decoded> {
        self.get_for(url, w, h, radius, Interest::default()).await
    }

    /// Like `get`, but a download still queued when every interested requester is gone
    /// is dropped (None) without being remembered as a failure.
    /// Failures go into a bounded negative cache: network errors, timeouts and server
    /// errors are retried after a minute, other failures after half an hour, and the set
    /// is reset at 10,000 entries. Failures and downloads are keyed by the normalized
    /// fetch URL; decoded memory entries also include the dimensions and corner radius.
    pub async fn get_for(
        &self,
        url: &str,
        w: u32,
        h: u32,
        radius: f32,
        interest: Interest,
    ) -> Option<Decoded> {
        let key = sized_url(url, w, h)?;
        if !radius.is_finite() {
            return None;
        }
        let radius = radius.clamp(0., w.min(h) as f32 / 2.);
        let memory_key = format!("{key}#{w}x{h}@{}", radius.to_bits());
        if let Some(hit) = self.memory.lock().unwrap().get(&memory_key) {
            return Some(hit);
        }
        let started = Instant::now();
        tracing::debug!(
            target: "image_perf",
            url = format_args!("{:016x}", url_hash(&key)),
            variant = format_args!("{w}x{h}@{radius}"),
            tracked = interest.0.is_some(),
            visible = interest.alive(),
            "image requested"
        );
        let _claim = Claim::new(&self.claims, &key, interest.clone());
        let result = self
            .get_decoded(&key, &memory_key, w, h, radius, &interest)
            .await;
        tracing::debug!(
            target: "image_perf",
            url = format_args!("{:016x}", url_hash(&key)),
            variant = format_args!("{w}x{h}@{radius}"),
            delivered = result.is_some(),
            total_ms = millis(started.elapsed()),
            "image request finished"
        );
        result
    }

    async fn get_decoded(
        &self,
        key: &str,
        memory_key: &str,
        w: u32,
        h: u32,
        radius: f32,
        interest: &Interest,
    ) -> Option<Decoded> {
        loop {
            let shared = self.get_shared(key, memory_key, w, h, radius).await;
            // A leader withdraws only once no requester it knew of is wanted, so a requester
            // that joined it meanwhile starts over (and is queued again) while still wanted.
            if matches!(shared, Shared::Withdrawn) && interest.alive() {
                tracing::debug!(
                    target: "image_perf",
                    url = format_args!("{:016x}", url_hash(key)),
                    "image retried after its leader withdrew"
                );
                continue;
            }
            return shared.ready();
        }
    }

    async fn get_shared(
        &self,
        key: &str,
        memory_key: &str,
        w: u32,
        h: u32,
        radius: f32,
    ) -> Shared<Decoded> {
        // Coalesce identical variants as well as downloads, including alternate-radius waiters.
        let waiter = {
            let mut decoding = self.decoding.lock().unwrap();
            if let Some(hit) = self.memory.lock().unwrap().get(memory_key) {
                return Shared::Ready(hit);
            }
            if let Some(waiters) = decoding.get_mut(memory_key) {
                let (tx, rx) = oneshot::channel();
                waiters.push(tx);
                Some(rx)
            } else {
                decoding.insert(memory_key.to_owned(), Vec::new());
                None
            }
        };
        if let Some(rx) = waiter {
            return rx.await.unwrap_or(Shared::Failed);
        }
        let mut guard = InflightGuard {
            inflight: &self.decoding,
            key: Some(memory_key.to_owned()),
        };
        let result = self.get_variant(key, memory_key, w, h, radius).await;
        guard.finish(result.clone());
        result
    }

    async fn get_variant(
        &self,
        key: &str,
        memory_key: &str,
        w: u32,
        h: u32,
        radius: f32,
    ) -> Shared<Decoded> {
        let waiter = {
            let mut inflight = self.inflight.lock().unwrap();
            if let Some(hit) = self.memory.lock().unwrap().get(memory_key) {
                return Shared::Ready(hit);
            }
            if self.failed_recently(key) {
                return Shared::Failed;
            }
            match inflight.get_mut(key) {
                Some(waiters) => {
                    let (tx, rx) = oneshot::channel();
                    waiters.push(tx);
                    Some(rx)
                }
                None => {
                    inflight.insert(key.to_owned(), Vec::new());
                    None
                }
            }
        };
        if let Some(rx) = waiter {
            return match rx.await.unwrap_or(Shared::Failed) {
                Shared::Ready(loaded) => self
                    .variant_of(loaded, memory_key, w, h, radius)
                    .await
                    .map_or(Shared::Failed, Shared::Ready),
                Shared::Failed => Shared::Failed,
                Shared::Withdrawn => Shared::Withdrawn,
            };
        }
        let mut guard = InflightGuard {
            inflight: &self.inflight,
            key: Some(key.to_owned()),
        };
        let result = match self.load(key, w, h, radius).await {
            Outcome::Loaded(loaded) => {
                self.memory
                    .lock()
                    .unwrap()
                    .put(memory_key.to_owned(), loaded.image.clone());
                Shared::Ready(loaded)
            }
            Outcome::Failed(ttl) => {
                self.remember_failure(key.to_owned(), ttl);
                Shared::Failed
            }
            Outcome::Withdrawn => Shared::Withdrawn,
        };
        guard.finish(result.clone());
        match result {
            Shared::Ready(loaded) => Shared::Ready(loaded.image),
            Shared::Failed => Shared::Failed,
            Shared::Withdrawn => Shared::Withdrawn,
        }
    }

    /// A coalesced caller's own size or radius, decoded from the leader's source bytes.
    async fn variant_of(
        &self,
        loaded: Loaded,
        memory_key: &str,
        w: u32,
        h: u32,
        radius: f32,
    ) -> Option<Decoded> {
        let image =
            if (loaded.image.width, loaded.image.height) == (w, h) && loaded.radius == radius {
                loaded.image
            } else {
                let permit = self.decoders.clone().acquire_owned().await.ok()?;
                if let Some(hit) = self.memory.lock().unwrap().get(memory_key) {
                    return Some(hit);
                }
                #[cfg(test)]
                let hook = self.blocking_hook.clone();
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    #[cfg(test)]
                    if let Some(hook) = hook {
                        hook("decode");
                    }
                    decode(&loaded.bytes, w, h, radius)
                })
                .await
                .ok()??
            };
        let mut memory = self.memory.lock().unwrap();
        if let Some(hit) = memory.get(memory_key) {
            return Some(hit);
        }
        memory.put(memory_key.to_owned(), image.clone());
        Some(image)
    }

    fn failed_recently(&self, key: &str) -> bool {
        let mut failed = self.failed.lock().unwrap();
        match failed.get(key) {
            Some(retry) if *retry > Instant::now() => true,
            Some(_) => {
                failed.remove(key);
                false
            }
            None => false,
        }
    }

    fn remember_failure(&self, key: String, ttl: Duration) {
        let now = Instant::now();
        let mut failed = self.failed.lock().unwrap();
        if failed.len() >= MAX_FAILED {
            failed.retain(|_, retry| *retry > now);
            if failed.len() >= MAX_FAILED {
                failed.clear();
            }
        }
        failed.insert(key, now + ttl);
    }

    pub fn memory_bytes(&self) -> usize {
        self.memory.lock().unwrap().bytes()
    }

    /// Counts and prunes the disk cache on the blocking pool; call once at startup.
    pub async fn maintain(&self) {
        let Some(dir) = self.disk.clone() else { return };
        let state = self.disk_state.clone();
        let cap = self.disk_cap;
        let Ok(permit) = self.persisters.clone().acquire_owned().await else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            state.maintain(&dir, cap);
        })
        .await;
    }

    /// Waits until queued and running cache writes have finished.
    #[cfg(test)]
    pub(crate) async fn settle(&self) {
        while self.writes.jobs.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    // Blocking work owns its permit, so a cancelled caller cannot exceed the bounds.
    async fn load(&self, key: &str, w: u32, h: u32, radius: f32) -> Outcome {
        let started = Instant::now();
        let hash = url_hash(key);
        let file = self.disk.as_ref().map(|dir| dir.join(file_key(key)));
        #[cfg(test)]
        let hook = self.blocking_hook.clone();
        if let Some(path) = file.clone() {
            let Ok(permit) = self.decoders.clone().acquire_owned().await else {
                return Outcome::Failed(TRANSIENT_FAILURE);
            };
            let waited = started.elapsed();
            let read_started = Instant::now();
            let loaded = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                #[cfg(test)]
                if let Some(hook) = hook {
                    hook("read");
                }
                std::fs::read(&path).ok().and_then(|bytes| {
                    let image = decode(&bytes, w, h, radius)?;
                    Some(Loaded {
                        bytes: Arc::new(bytes),
                        image,
                        radius,
                    })
                })
            })
            .await
            .ok()
            .flatten();
            tracing::debug!(
                target: "image_perf",
                url = format_args!("{hash:016x}"),
                variant = format_args!("{w}x{h}@{radius}"),
                hit = loaded.is_some(),
                decode_wait_ms = millis(waited),
                read_decode_ms = millis(read_started.elapsed()),
                "image disk cache"
            );
            if let Some(loaded) = loaded {
                return Outcome::Loaded(loaded);
            }
        }
        let wait_started = Instant::now();
        let claims = self.claims.clone();
        let wanted_key = key.to_owned();
        let still_wanted = move || wanted(&claims, &wanted_key);
        let slot = if still_wanted() {
            self.downloads.acquire(still_wanted.clone()).await
        } else {
            None
        };
        let Some(slot) = slot.filter(|_| still_wanted()) else {
            tracing::debug!(
                target: "image_perf",
                url = format_args!("{hash:016x}"),
                download_wait_ms = millis(wait_started.elapsed()),
                "image stale: dropped before download"
            );
            return Outcome::Withdrawn;
        };
        let download_wait = wait_started.elapsed();
        let download_started = Instant::now();
        let fetched = tokio::time::timeout(Duration::from_secs(10), self.fetch.get(key)).await;
        let download = download_started.elapsed();
        let bytes = match fetched {
            Ok(Ok(bytes)) if bytes.len() <= MAX_DOWNLOAD => Ok(bytes),
            Ok(Ok(_)) => Err(PERMANENT_FAILURE),
            Ok(Err(error)) => Err(failure_ttl(&error)),
            Err(_elapsed) => Err(TRANSIENT_FAILURE),
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(ttl) => {
                tracing::debug!(
                    target: "image_perf",
                    url = format_args!("{hash:016x}"),
                    download_wait_ms = millis(download_wait),
                    download_ms = millis(download),
                    retry_s = ttl.as_secs(),
                    "image download failed"
                );
                return Outcome::Failed(ttl);
            }
        };
        let decode_wait_started = Instant::now();
        // The download slot is kept until a decoder takes the bytes, so at most DOWNLOADS
        // responses wait for one: downloads slow down rather than pile up when decoding lags.
        let Ok(permit) = self.decoders.clone().acquire_owned().await else {
            return Outcome::Failed(TRANSIENT_FAILURE);
        };
        drop(slot);
        let decode_wait = decode_wait_started.elapsed();
        let decode_started = Instant::now();
        #[cfg(test)]
        let hook = self.blocking_hook.clone();
        let decoded = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            #[cfg(test)]
            if let Some(hook) = hook {
                hook("decode");
            }
            (decode(&bytes, w, h, radius), Arc::new(bytes))
        })
        .await;
        let Ok((decoded, bytes)) = decoded else {
            return Outcome::Failed(TRANSIENT_FAILURE);
        };
        tracing::debug!(
            target: "image_perf",
            url = format_args!("{hash:016x}"),
            variant = format_args!("{w}x{h}@{radius}"),
            decoded = decoded.is_some(),
            bytes = bytes.len(),
            download_wait_ms = millis(download_wait),
            download_ms = millis(download),
            decode_wait_ms = millis(decode_wait),
            decode_ms = millis(decode_started.elapsed()),
            "image downloaded"
        );
        let Some(image) = decoded else {
            return Outcome::Failed(PERMANENT_FAILURE);
        };
        if let Some(path) = file {
            self.persist(path, bytes.clone(), hash);
        }
        Outcome::Loaded(Loaded {
            bytes,
            image,
            radius,
        })
    }

    /// Writes downloaded bytes to the disk cache after delivery, one write at a time.
    fn persist(&self, path: PathBuf, bytes: Arc<Vec<u8>>, hash: u64) {
        let Some(pending) = PendingWrite::reserve(&self.writes, bytes.len()) else {
            tracing::debug!(
                target: "image_perf",
                url = format_args!("{hash:016x}"),
                "image write skipped: backlog full"
            );
            return;
        };
        let persisters = self.persisters.clone();
        let state = self.disk_state.clone();
        let cap = self.disk_cap;
        #[cfg(test)]
        let hook = self.blocking_hook.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let Ok(permit) = persisters.acquire_owned().await else {
                return;
            };
            let waited = started.elapsed();
            let _ = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let _pending = pending;
                #[cfg(test)]
                if let Some(hook) = &hook {
                    hook("write");
                }
                let io = state.io.lock().unwrap();
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let previous = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                if let Err(e) = write_atomically(
                    &path,
                    &bytes,
                    #[cfg(test)]
                    hook.as_ref(),
                ) {
                    tracing::debug!(kind = ?e.kind(), "image cache write failed");
                } else {
                    let total = state.bytes.load(Ordering::SeqCst).saturating_sub(previous)
                        + bytes.len() as u64;
                    state.bytes.store(total, Ordering::SeqCst);
                }
                drop(io);
                if state.bytes.load(Ordering::SeqCst) > cap
                    && let Some(dir) = path.parent()
                {
                    state.maintain(dir, cap);
                }
            })
            .await;
            tracing::debug!(
                target: "image_perf",
                url = format_args!("{hash:016x}"),
                write_wait_ms = millis(waited),
                write_ms = millis(started.elapsed() - waited),
                "image persisted"
            );
        });
    }
}

/// Suffix of a cache file still being written; only a complete file is renamed to `.img`.
const PARTIAL_SUFFIX: &str = ".tmp";

/// Writes through a temporary file in the same directory and renames it into place, so a
/// concurrent reader or a crash mid-write never leaves a partial image at `path`.
fn write_atomically(
    path: &Path,
    bytes: &[u8],
    #[cfg(test)] hook: Option<&BlockingHook>,
) -> io::Result<()> {
    use std::io::Write as _;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut partial = tempfile::Builder::new()
        .suffix(PARTIAL_SUFFIX)
        .tempfile_in(dir)?;
    let (head, tail) = bytes.split_at(bytes.len() / 2);
    partial.write_all(head)?;
    #[cfg(test)]
    if let Some(hook) = hook {
        hook("write-partial");
    }
    partial.write_all(tail)?;
    // A failed rename drops the temporary file, which deletes it.
    partial.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Deletes the least recently modified images until the directory is under `cap` bytes.
/// Partial files left by an interrupted write are deleted and not counted; callers hold
/// the cache's I/O lock, so no write of this process is in progress.
pub fn prune_disk(dir: &Path, cap: u64) -> io::Result<u64> {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                let name = e.file_name();
                let name = name.to_string_lossy();
                if meta.is_file() && name.ends_with(PARTIAL_SUFFIX) {
                    if let Err(e) = std::fs::remove_file(e.path()) {
                        tracing::debug!(kind = ?e.kind(), "image cache partial delete failed");
                    }
                    return None;
                }
                (meta.is_file() && name.ends_with(".img")).then(|| {
                    (
                        meta.modified().unwrap_or(std::time::UNIX_EPOCH),
                        meta.len(),
                        e.path(),
                    )
                })
            })
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, size, path) in files {
        if total <= cap {
            break;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => total -= size,
            Err(e) => tracing::debug!(kind = ?e.kind(), "image cache delete failed"),
        }
    }
    Ok(total)
}

pub struct HttpFetch {
    client: reqwest::Client,
    #[cfg(any(test, feature = "test-support"))]
    offline: bool,
}

impl HttpFetch {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTP client");
        Self {
            client,
            #[cfg(any(test, feature = "test-support"))]
            offline: false,
        }
    }
}

impl Default for HttpFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetch for HttpFetch {
    async fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.offline {
            panic!("synthetic disk-cache test must not fetch");
        }
        let mut response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|_| FetchError::Network)?;
        if !response.status().is_success() {
            return Err(FetchError::Status(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_DOWNLOAD as u64)
        {
            return Err(FetchError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| FetchError::Network)? {
            if body.len() + chunk.len() > MAX_DOWNLOAD {
                return Err(FetchError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn disk_test_images(dir: &Path, url: &str, px: u32) -> Images<HttpFetch> {
    let key = sized_url(url, px, px).unwrap();
    let mut bytes = io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(px, px, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    std::fs::write(dir.join(file_key(&key)), bytes.into_inner()).unwrap();
    let mut fetch = HttpFetch::new();
    fetch.offline = true;
    Images::new(fetch, Some(dir.to_owned()))
}

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn seed_test_image(
    images: &Images<HttpFetch>,
    url: &str,
    px: u32,
    radius: f32,
    decoded: Decoded,
) {
    let key = sized_url(url, px, px).unwrap();
    images
        .memory
        .lock()
        .unwrap()
        .put(format!("{key}#{px}x{px}@{}", radius.to_bits()), decoded);
    // A wrong-size test request must fail locally, never reach the HTTP fetcher.
    images
        .failed
        .lock()
        .unwrap()
        .insert(key, Instant::now() + PERMANENT_FAILURE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::Notify;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 10, 10, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[derive(Default)]
    struct FakeFetch {
        calls: AtomicUsize,
        gate: Option<Arc<Notify>>,
        /// Holds only URLs containing "hang", leaving other downloads free.
        hang: Option<Arc<Notify>>,
        urls: Mutex<Vec<String>>,
    }

    impl Fetch for FakeFetch {
        async fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.urls.lock().unwrap().push(url.to_owned());
            if let Some(gate) = &self.gate {
                gate.notified().await;
            }
            if let Some(hang) = &self.hang
                && url.contains("hang")
            {
                hang.notified().await;
            }
            if url.contains("flaky") {
                Err(FetchError::Network)
            } else if url.contains("unavailable") {
                Err(FetchError::Status(503))
            } else if url.contains("missing") {
                Err(FetchError::Status(404))
            } else if url.contains("garbage") {
                Ok(b"<html>not an image</html>".to_vec())
            } else if url.contains("huge") {
                Ok(png(5000, 1))
            } else {
                Ok(png(8, 4))
            }
        }
    }

    const OK: &str = "https://lh3.googleusercontent.com/fake-ok=w60-h60-l90-rj";

    #[test]
    fn generated_playlist_images_keep_their_query_and_fixed_size() {
        for url in [
            "https://music.youtube.com/image/mixart?r=synthetic%2Fmix&x=1",
            "https://www.gstatic.com/youtube/media/ytm/images/liked-music.png",
        ] {
            assert_eq!(sized_url(url, 120, 120).as_deref(), Some(url));
        }
    }

    #[test]
    fn generated_playlist_image_hosts_reject_other_paths_and_unsafe_urls() {
        for url in [
            "https://music.youtube.com/browse/abc",
            "https://music.youtube.com/image/other",
            "https://www.gstatic.com/other/image.png",
            "https://www.gstatic.com/youtube-evil/image.png",
            "http://music.youtube.com/image/mixart?r=fake",
            "https://user@music.youtube.com/image/mixart",
            "https://www.gstatic.com:8443/youtube/image.png",
            "https://www.gstatic.com.evil.example/youtube/image.png",
        ] {
            assert_eq!(sized_url(url, 60, 60), None);
        }
    }

    #[test]
    fn urls_are_sized_and_restricted() {
        assert_eq!(
            sized_url(OK, 120, 120).unwrap(),
            "https://lh3.googleusercontent.com/fake-ok=w120-h120-l90-rj"
        );
        assert_eq!(
            sized_url("https://yt3.ggpht.com/abc", 80, 80).unwrap(),
            "https://yt3.ggpht.com/abc=w80-h80-l90-rj"
        );
        let yt = "https://i.ytimg.com/vi/aaaaaaaaaaa/sddefault.jpg";
        assert_eq!(sized_url(yt, 120, 120).unwrap(), yt);
        for bad in [
            "http://lh3.googleusercontent.com/x",
            "https://evil.example/x.png",
            "file:///C:/x.png",
            "not a url",
            "https://lh3.googleusercontent.com.evil.example/x",
            "https://user@lh3.googleusercontent.com/x",
        ] {
            assert_eq!(sized_url(bad, 60, 60), None, "{bad}");
        }
        assert_eq!(sized_url(OK, 0, 60), None);
        assert_eq!(sized_url(OK, 5000, 60), None);
    }

    #[test]
    fn url_hosts_match_the_briefs_explicit_allowlist() {
        for host in ["yt3.googleusercontent.com", "yt3.ggpht.com"]
            .into_iter()
            .map(str::to_owned)
            .chain((3..=9).map(|n| format!("lh{n}.googleusercontent.com")))
        {
            assert_eq!(
                sized_url(&format!("https://{host}/fake"), 60, 60),
                Some(format!("https://{host}/fake=w60-h60-l90-rj"))
            );
        }
        for host in std::iter::once("i.ytimg.com".to_owned())
            .chain((1..=9).map(|n| format!("i{n}.ytimg.com")))
        {
            let url = format!("https://{host}/fake.jpg");
            assert_eq!(sized_url(&url, 60, 60), Some(url));
        }
        let unexpected: Vec<_> = [
            "https://lh.googleusercontent.com/fake",
            "https://lh0.googleusercontent.com/fake",
            "https://lh1.googleusercontent.com/fake",
            "https://lh2.googleusercontent.com/fake",
            "https://lh10.googleusercontent.com/fake",
            "https://i0.ytimg.com/fake.jpg",
            "https://i10.ytimg.com/fake.jpg",
            "https://ix.ytimg.com/fake.jpg",
            "https://i99.ytimg.com/fake.jpg",
        ]
        .into_iter()
        .filter(|url| sized_url(url, 60, 60).is_some())
        .collect();
        assert!(
            unexpected.is_empty(),
            "accepted outside the brief's allowlist: {unexpected:?}"
        );
    }

    #[test]
    fn default_https_port_is_normalized_and_other_ports_are_rejected() {
        assert_eq!(
            sized_url("https://lh3.googleusercontent.com:443/fake", 60, 60),
            Some("https://lh3.googleusercontent.com/fake=w60-h60-l90-rj".to_owned())
        );
        assert_eq!(
            sized_url("https://lh3.googleusercontent.com:8443/fake", 60, 60),
            None
        );
        assert_eq!(
            sized_url("https://i.ytimg.com:443/fake.jpg", 60, 60),
            Some("https://i.ytimg.com/fake.jpg".to_owned())
        );
        assert_eq!(sized_url("https://i.ytimg.com:8443/fake.jpg", 60, 60), None);
    }

    #[test]
    fn decode_crops_resizes_and_rejects_bad_input() {
        let d = decode(&png(8, 4), 6, 6, 0.).unwrap();
        assert_eq!(
            (d.width, d.height, d.rgba.as_ref().len()),
            (6, 6, 6 * 6 * 4)
        );
        assert!(decode(b"definitely not an image", 6, 6, 0.).is_none());
        assert!(decode(&png(5000, 1), 6, 6, 0.).is_none(), "dimension limit");
    }

    #[test]
    fn decode_rejects_invalid_output_dimensions() {
        let bytes = png(8, 4);
        for (w, h) in [(0, 5), (5, 0), (5000, 5), (5, 5000)] {
            assert!(decode(&bytes, w, h, 0.).is_none(), "{w} x {h}");
        }
    }

    #[test]
    fn decode_center_crops_before_resizing_extreme_aspect_ratios() {
        for (width, height, size) in [(3, 1, 9), (1, 3, 9), (4096, 1, 80)] {
            let mut source =
                image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
            source.put_pixel(
                (width - 1) / 2,
                (height - 1) / 2,
                image::Rgba([0, 255, 0, 255]),
            );
            let mut bytes = io::Cursor::new(Vec::new());
            source
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let result = decode(bytes.get_ref(), size, size, 0.).unwrap();
            assert_eq!(
                (result.width, result.height, result.rgba.as_ref().len()),
                (size, size, (size * size * 4) as usize)
            );
            assert!(
                result
                    .rgba
                    .as_ref()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| *pixel == [0, 255, 0, 255]),
                "crop first: pixels outside the center crop must not bleed into the resize"
            );
        }
    }

    #[tokio::test]
    async fn fixed_url_failures_are_shared_across_sizes() {
        let images = Images::new(FakeFetch::default(), None);
        for name in ["missing", "garbage", "huge"] {
            let url = format!("https://i.ytimg.com/fake-{name}.jpg");
            assert!(images.get(&url, 40, 40, 0.).await.is_none());
            assert!(images.get(&url, 80, 80, 0.).await.is_none());
        }
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn fixed_url_download_is_shared_across_sizes() {
        let gate = Arc::new(Notify::new());
        let images = Arc::new(Images::new(
            FakeFetch {
                gate: Some(gate.clone()),
                ..FakeFetch::default()
            },
            None,
        ));
        let mut tasks = Vec::new();
        for size in [40, 80] {
            let images = images.clone();
            tasks.push(tokio::spawn(async move {
                images
                    .get("https://i.ytimg.com/fake.jpg", size, size, 0.)
                    .await
            }));
        }
        wait_until(|| {
            let flights = images.inflight.lock().unwrap();
            flights.len() + flights.values().map(Vec::len).sum::<usize>() == 2
                && images.fetch.calls.load(Ordering::SeqCst) >= 1
        })
        .await;
        gate.notify_waiters();
        for (task, size) in tasks.into_iter().zip([40, 80]) {
            let result = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(
                (result.width, result.height, result.rgba.as_ref().len()),
                (size, size, (size * size * 4) as usize)
            );
            assert!(
                images
                    .get("https://i.ytimg.com/fake.jpg", size, size, 0.)
                    .await
                    .is_some()
            );
        }
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelled_blocking_operations_keep_decoder_permits() {
        for stage in ["read", "decode"] {
            let dir = tempfile::tempdir().unwrap();
            let mut images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
            let entered = Arc::new(AtomicUsize::new(0));
            let active = Arc::new(AtomicUsize::new(0));
            let peak = Arc::new(AtomicUsize::new(0));
            let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
            let (count, running, maximum, gate) = (
                entered.clone(),
                active.clone(),
                peak.clone(),
                release.clone(),
            );
            images.blocking_hook = Some(Arc::new(move |current| {
                if current != stage {
                    return;
                }
                let n = running.fetch_add(1, Ordering::SeqCst) + 1;
                maximum.fetch_max(n, Ordering::SeqCst);
                count.fetch_add(1, Ordering::SeqCst);
                let (lock, ready) = &*gate;
                let released = lock.lock().unwrap();
                let _ = ready
                    .wait_timeout_while(released, Duration::from_secs(5), |released| !*released)
                    .unwrap();
                running.fetch_sub(1, Ordering::SeqCst);
            }));
            let images = Arc::new(images);
            let mut tasks = Vec::new();
            for n in 0..DECODERS * 2 {
                let images = images.clone();
                tasks.push(tokio::spawn(async move {
                    images
                        .get(&format!("https://i.ytimg.com/fake-{n}.jpg"), 40, 40, 0.)
                        .await
                }));
                if n < DECODERS {
                    wait_until(|| entered.load(Ordering::SeqCst) > n).await;
                    let task = tasks.pop().unwrap();
                    task.abort();
                    assert!(task.await.unwrap_err().is_cancelled());
                }
            }
            wait_until(|| images.inflight.lock().unwrap().len() == DECODERS).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let held = images.decoders.available_permits();
            let peak_while_gated = peak.load(Ordering::SeqCst);
            *release.0.lock().unwrap() = true;
            release.1.notify_all();
            for task in tasks {
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), task)
                        .await
                        .unwrap()
                        .unwrap()
                        .is_some()
                );
            }
            wait_until(|| active.load(Ordering::SeqCst) == 0).await;
            assert_eq!(held, 0, "{stage}: detached blocking work owns all permits");
            assert!(
                peak_while_gated <= DECODERS,
                "{stage}: {peak_while_gated} simultaneous operations"
            );
            assert!(
                peak.load(Ordering::SeqCst) <= DECODERS,
                "{stage}: worker bound"
            );
        }
    }

    #[tokio::test]
    async fn cache_writes_are_detached_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let (running, maximum, gate) = (active.clone(), peak.clone(), release.clone());
        images.blocking_hook = Some(Arc::new(move |stage| {
            if stage != "write" {
                return;
            }
            let n = running.fetch_add(1, Ordering::SeqCst) + 1;
            maximum.fetch_max(n, Ordering::SeqCst);
            let (lock, ready) = &*gate;
            let released = lock.lock().unwrap();
            let _ = ready
                .wait_timeout_while(released, Duration::from_secs(5), |released| !*released)
                .unwrap();
            running.fetch_sub(1, Ordering::SeqCst);
        }));
        let count = DECODERS * 2;
        for n in 0..count {
            let url = format!("https://i.ytimg.com/fake-{n}.jpg");
            let delivered =
                tokio::time::timeout(Duration::from_secs(2), images.get(&url, 40, 40, 0.))
                    .await
                    .expect("delivery does not wait for gated writes");
            assert!(delivered.is_some());
        }
        wait_until(|| active.load(Ordering::SeqCst) == 1).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(images.persisters.available_permits(), 0);
        assert_eq!(images.writes.jobs.load(Ordering::SeqCst), count);
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        images.settle().await;
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), count);
        assert_eq!(peak.load(Ordering::SeqCst), PERSISTERS, "write bound");
        assert_eq!(images.persisters.available_permits(), PERSISTERS);
        assert_eq!(images.writes.bytes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn bad_images_fail_once_and_are_not_refetched() {
        let images = Images::new(FakeFetch::default(), None);
        for url in [
            "https://lh3.googleusercontent.com/missing",
            "https://lh3.googleusercontent.com/garbage",
            "https://lh3.googleusercontent.com/huge",
        ] {
            assert!(images.get(url, 40, 40, 0.).await.is_none());
            assert!(images.get(url, 40, 40, 0.).await.is_none());
        }
        assert_eq!(
            images.fetch.calls.load(Ordering::SeqCst),
            3,
            "each failure is fetched once"
        );
        assert!(
            images
                .get("https://evil.example/x.png", 40, 40, 0.)
                .await
                .is_none()
        );
        assert_eq!(
            images.fetch.calls.load(Ordering::SeqCst),
            3,
            "disallowed hosts are never fetched"
        );
    }

    #[tokio::test]
    async fn concurrent_requests_share_one_download_and_memory_serves_repeats() {
        let gate = Arc::new(Notify::new());
        let images = Arc::new(Images::new(
            FakeFetch {
                gate: Some(gate.clone()),
                ..FakeFetch::default()
            },
            None,
        ));
        let mut tasks = Vec::new();
        for _ in 0..5 {
            let images = images.clone();
            tasks.push(tokio::spawn(
                async move { images.get(OK, 40, 40, 0.).await },
            ));
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        gate.notify_waiters();
        for t in tasks {
            assert!(t.await.unwrap().is_some());
        }
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
        assert!(images.get(OK, 40, 40, 0.).await.is_some());
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn disk_cache_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let first = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        assert!(first.get(OK, 40, 40, 0.).await.is_some());
        first.settle().await;
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let second = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        assert!(second.get(OK, 40, 40, 0.).await.is_some());
        assert_eq!(second.fetch.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn rounded_variants_share_pixels_include_radius_and_keep_disk_source() {
        let dir = tempfile::tempdir().unwrap();
        let images = Images::new(FakeFetch::default(), Some(dir.path().to_owned()));
        let first = images.get(OK, 280, 280, 14.).await.unwrap();
        let again = images.get(OK, 280, 280, 14.).await.unwrap();
        assert_eq!(first.rgba.as_ref().as_ptr(), again.rgba.as_ref().as_ptr());
        let delivered = first.clone();
        assert!(
            Arc::ptr_eq(&first.rgba, &delivered.rgba),
            "delivery shares the cache allocation"
        );
        let larger_radius = images.get(OK, 280, 280, 28.).await.unwrap();
        let smaller = images.get(OK, 98, 98, 14.).await.unwrap();
        assert_ne!(first.rgba.as_ref(), larger_radius.rgba.as_ref());
        assert_eq!((smaller.width, smaller.height), (98, 98));
        let circle = images.get(OK, 280, 280, 140.).await.unwrap();
        let clamped = images.get(OK, 280, 280, 500.).await.unwrap();
        assert_eq!(
            circle.rgba.as_ref().as_ptr(),
            clamped.rgba.as_ref().as_ptr()
        );
        assert_eq!(images.memory_bytes(), 3 * 280 * 280 * 4 + 98 * 98 * 4);
        assert_eq!(images.memory.lock().unwrap().cap, MEMORY_CAP_BYTES);
        images.settle().await;
        let source =
            std::fs::read(dir.path().join(file_key(&sized_url(OK, 280, 280).unwrap()))).unwrap();
        assert_eq!(
            source,
            png(8, 4),
            "disk stores downloaded bytes without the mask"
        );
        let raw = decode(&source, 280, 280, 0.).unwrap();
        assert_eq!(raw.rgba[3], 255);
        assert_eq!(first.rgba[3], 0);
        assert_eq!(first.accent, raw.accent);
    }

    #[test]
    fn rounded_accent_matches_unrounded_even_when_colour_only_occurs_in_corners() {
        let mut source = image::RgbaImage::from_pixel(64, 64, image::Rgba([128, 128, 128, 255]));
        for y in 0..12 {
            for x in 0..12 {
                source.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        source
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let raw = decode(bytes.get_ref(), 64, 64, 0.).unwrap();
        assert!(raw.accent.is_some());
        for radius in [4., 12., 32.] {
            let rounded = decode(bytes.get_ref(), 64, 64, radius).unwrap();
            assert_eq!(rounded.accent, raw.accent);
            assert_eq!(
                crate::artwork_accent::AccentCache::default().resolve("fake", 64, Some(&rounded)),
                raw.accent
            );
        }
    }

    #[tokio::test]
    async fn simultaneous_radius_variants_share_download_and_each_stored_allocation() {
        let gate = Arc::new(Notify::new());
        let mut images = Images::new(
            FakeFetch {
                gate: Some(gate.clone()),
                ..FakeFetch::default()
            },
            None,
        );
        let decodes = Arc::new(AtomicUsize::new(0));
        let count = decodes.clone();
        images.blocking_hook = Some(Arc::new(move |op| {
            if op == "decode" {
                count.fetch_add(1, Ordering::SeqCst);
            }
        }));
        let images = Arc::new(images);
        let mut tasks = Vec::new();
        for i in 0..32 {
            let images = images.clone();
            tasks.push(tokio::spawn(async move {
                images
                    .get(OK, 80, 80, if i % 2 == 0 { 4. } else { 20. })
                    .await
                    .unwrap()
            }));
        }
        while images
            .decoding
            .lock()
            .unwrap()
            .values()
            .map(Vec::len)
            .sum::<usize>()
            < 30
        {
            tokio::task::yield_now().await;
        }
        gate.notify_one();
        let mut addresses = [None, None];
        for (i, task) in tasks.into_iter().enumerate() {
            let d = task.await.unwrap();
            let ptr = d.rgba.as_ref().as_ptr() as usize;
            match addresses[i % 2] {
                Some(expected) => assert_eq!(expected, ptr),
                None => addresses[i % 2] = Some(ptr),
            }
        }
        assert_ne!(addresses[0], addresses[1]);
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            decodes.load(Ordering::SeqCst),
            2,
            "each radius is decoded and masked only once"
        );
        assert_eq!(images.memory_bytes(), 2 * 80 * 80 * 4);
    }

    #[tokio::test]
    async fn decoded_pressure_evicts_without_denying_visible_images() {
        let images = Images::new(FakeFetch::default(), None);
        let mut displayed = Vec::new();
        for i in 0..80 {
            let d = images
                .get(&format!("https://i.ytimg.com/pressure-{i}"), 490, 490, 14.)
                .await
                .unwrap();
            assert_eq!(d.rgba[(245 * 490 + 245) * 4 + 3], 255);
            displayed.push(d);
            assert!(images.memory_bytes() <= MEMORY_CAP_BYTES);
        }
        assert!(images.memory.lock().unwrap().entries.len() < displayed.len());
        assert_eq!(
            displayed[0].rgba[(245 * 490 + 245) * 4 + 3],
            255,
            "eviction does not blank existing image handles"
        );
    }

    #[test]
    fn memory_lru_stays_under_its_cap() {
        let mut lru = Lru::new(100);
        let img = |n: usize| Decoded::from_rgba(&vec![0; n], (n / 4) as u32, 1);
        lru.put("a".into(), img(60));
        lru.put("b".into(), img(32));
        assert!(lru.get("a").is_some());
        lru.put("c".into(), img(32));
        assert!(lru.get("b").is_none(), "least recently used goes first");
        assert!(lru.get("a").is_some() && lru.get("c").is_some());
        assert!(lru.bytes() <= 100);
        lru.put("big".into(), img(500));
        assert!(
            lru.get("big").is_none(),
            "an entry larger than the cap is not kept"
        );
    }

    #[test]
    fn prune_removes_oldest_files_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let path = dir.path().join(format!("{name}.img"));
            std::fs::write(&path, vec![0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(now - std::time::Duration::from_secs(1000 - i as u64 * 100))
                .unwrap();
        }
        prune_disk(dir.path(), 250).unwrap();
        assert!(!dir.path().join("old.img").exists());
        assert!(dir.path().join("mid.img").exists() && dir.path().join("new.img").exists());
    }

    fn disk_bytes(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum()
    }

    #[tokio::test]
    async fn disk_cache_stays_under_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let cap = png(8, 4).len() as u64 * 3;
        let images =
            Images::with_disk_cap(FakeFetch::default(), Some(dir.path().to_path_buf()), cap);
        for i in 0..10 {
            assert!(
                images
                    .get(
                        &format!("https://lh3.googleusercontent.com/fake-{i}"),
                        40,
                        40,
                        0.
                    )
                    .await
                    .is_some()
            );
            images.settle().await;
            assert!(disk_bytes(dir.path()) <= cap);
        }
        assert!(disk_bytes(dir.path()) > 0);
        assert_eq!(prune_disk(dir.path(), cap).unwrap(), disk_bytes(dir.path()));
    }

    #[tokio::test]
    async fn startup_maintenance_counts_and_prunes_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..5 {
            std::fs::write(dir.path().join(format!("{i}.img")), [0; 100]).unwrap();
        }
        let partial = dir.path().join("interrupted.tmp");
        std::fs::write(&partial, [0; 33]).unwrap();
        let images =
            Images::with_disk_cap(FakeFetch::default(), Some(dir.path().to_path_buf()), 250);
        images.maintain().await;
        assert!(!partial.exists());
        assert_eq!(images.disk_state.bytes.load(Ordering::Relaxed), 200);
        assert_eq!(disk_bytes(dir.path()), 200);
        assert!(images.get(OK, 40, 40, 0.).await.is_some());
        images.settle().await;
        assert!(disk_bytes(dir.path()) <= 250);
    }

    async fn hold_downloads(images: &Images<FakeFetch>) -> Vec<GatePermit> {
        let mut slots = Vec::new();
        for _ in 0..DOWNLOADS {
            slots.push(images.downloads.acquire(|| true).await.unwrap());
        }
        slots
    }

    async fn wait_until(mut condition: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !condition() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("test request reached its gate");
    }

    #[tokio::test]
    async fn cancelled_leader_does_not_block_followers() {
        for (waiting_for_permit, url, follower_size) in [
            (false, OK, 40),
            (true, OK, 40),
            (false, "https://i.ytimg.com/fake.jpg", 80),
            (true, "https://i.ytimg.com/fake.jpg", 80),
        ] {
            let gate = Arc::new(Notify::new());
            let images = Arc::new(Images::new(
                FakeFetch {
                    gate: Some(gate.clone()),
                    ..FakeFetch::default()
                },
                None,
            ));
            let permits = if waiting_for_permit {
                Some(hold_downloads(&images).await)
            } else {
                None
            };
            let leader_images = images.clone();
            let leader = tokio::spawn(async move { leader_images.get(url, 40, 40, 0.).await });
            wait_until(|| {
                if waiting_for_permit {
                    !images.inflight.lock().unwrap().is_empty()
                } else {
                    images.fetch.calls.load(Ordering::SeqCst) == 1
                }
            })
            .await;
            let follower_images = images.clone();
            let follower = tokio::spawn(async move {
                follower_images
                    .get(url, follower_size, follower_size, 0.)
                    .await
            });
            wait_until(|| {
                images
                    .decoding
                    .lock()
                    .unwrap()
                    .values()
                    .any(|waiters| !waiters.is_empty())
                    || images
                        .inflight
                        .lock()
                        .unwrap()
                        .values()
                        .any(|waiters| !waiters.is_empty())
            })
            .await;
            leader.abort();
            assert!(leader.await.unwrap_err().is_cancelled());
            assert!(
                tokio::time::timeout(Duration::from_secs(2), follower)
                    .await
                    .unwrap()
                    .unwrap()
                    .is_none()
            );
            drop(permits);
            gate.notify_one();
            assert!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    images.get(url, follower_size, follower_size, 0.)
                )
                .await
                .unwrap()
                .is_some()
            );
            assert_eq!(
                images.fetch.calls.load(Ordering::SeqCst),
                if waiting_for_permit { 1 } else { 2 }
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn slow_download_times_out_and_is_not_refetched() {
        let images = Images::new(
            FakeFetch {
                gate: Some(Arc::new(Notify::new())),
                ..FakeFetch::default()
            },
            None,
        );
        assert!(images.get(OK, 40, 40, 0.).await.is_none());
        assert!(images.get(OK, 40, 40, 0.).await.is_none());
        assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
    }

    fn seed_disk(dir: &Path, url: &str, px: u32) {
        let key = sized_url(url, px, px).unwrap();
        std::fs::write(dir.join(file_key(&key)), png(8, 4)).unwrap();
    }

    fn hanging(hang: &Arc<Notify>) -> FakeFetch {
        FakeFetch {
            hang: Some(hang.clone()),
            ..FakeFetch::default()
        }
    }

    fn fetched(images: &Images<FakeFetch>, needle: &str) -> usize {
        let urls = images.fetch.urls.lock().unwrap();
        urls.iter().filter(|url| url.contains(needle)).count()
    }

    /// Fills every download slot with a download that waits on `hang`.
    async fn occupy_download_slots(
        images: &Arc<Images<FakeFetch>>,
    ) -> Vec<tokio::task::JoinHandle<Option<Decoded>>> {
        let tasks = (0..DOWNLOADS)
            .map(|n| {
                let images = images.clone();
                tokio::spawn(async move {
                    images
                        .get(&format!("https://i.ytimg.com/hang-{n}.jpg"), 40, 40, 0.)
                        .await
                })
            })
            .collect();
        wait_until(|| fetched(images, "hang") == DOWNLOADS).await;
        tasks
    }

    #[tokio::test]
    async fn disk_hit_is_not_blocked_by_hung_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let hang = Arc::new(Notify::new());
        let images = Arc::new(Images::new(hanging(&hang), Some(dir.path().to_path_buf())));
        let cached = "https://i.ytimg.com/cached.jpg";
        seed_disk(dir.path(), cached, 40);
        let hung = occupy_download_slots(&images).await;
        let hit =
            tokio::time::timeout(Duration::from_secs(2), images.get(cached, 40, 40, 0.)).await;
        assert!(
            hit.expect("disk hit waited behind hung downloads")
                .is_some()
        );
        assert_eq!(fetched(&images, "cached"), 0);
        hang.notify_waiters();
        for task in hung {
            assert!(task.await.unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn delivery_happens_before_persistence_completes() {
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let gate = release.clone();
        images.blocking_hook = Some(Arc::new(move |stage| {
            if stage == "write" {
                let (lock, ready) = &*gate;
                let released = lock.lock().unwrap();
                let _ = ready
                    .wait_timeout_while(released, Duration::from_secs(5), |released| !*released)
                    .unwrap();
            }
        }));
        let delivered =
            tokio::time::timeout(Duration::from_secs(2), images.get(OK, 40, 40, 0.)).await;
        let written_before_release = std::fs::read_dir(dir.path()).unwrap().count();
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        assert!(
            delivered
                .expect("delivery waited for the disk write")
                .is_some()
        );
        assert_eq!(written_before_release, 0, "the write was still gated");
        images.settle().await;
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn stale_request_is_dropped_before_download() {
        let hang = Arc::new(Notify::new());
        let images = Arc::new(Images::new(hanging(&hang), None));
        let hung = occupy_download_slots(&images).await;
        let owner = Arc::new(());
        let interest = Interest::of(&owner);
        let stale_images = images.clone();
        let stale = tokio::spawn(async move {
            stale_images
                .get_for("https://i.ytimg.com/stale.jpg", 40, 40, 0., interest)
                .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        // The requester leaves (navigation or a replaced row) while the download is queued.
        drop(owner);
        hang.notify_waiters();
        for task in hung {
            assert!(task.await.unwrap().is_some());
        }
        assert!(stale.await.unwrap().is_none());
        assert_eq!(
            fetched(&images, "stale"),
            0,
            "withdrawn work never reaches the network"
        );
        assert!(
            images
                .get("https://i.ytimg.com/stale.jpg", 40, 40, 0.)
                .await
                .is_some(),
            "a withdrawal is not cached as a failure"
        );
        assert_eq!(fetched(&images, "stale"), 1);
    }

    #[tokio::test]
    async fn newest_requests_take_free_download_slots_first() {
        let hang = Arc::new(Notify::new());
        let images = Arc::new(Images::new(hanging(&hang), None));
        let hung = occupy_download_slots(&images).await;
        let mut queued = Vec::new();
        for name in ["older", "newer"] {
            let images = images.clone();
            queued.push(tokio::spawn(async move {
                images
                    .get(&format!("https://i.ytimg.com/{name}.jpg"), 40, 40, 0.)
                    .await
            }));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        hang.notify_one();
        wait_until(|| fetched(&images, "older") + fetched(&images, "newer") > 0).await;
        let first = images
            .fetch
            .urls
            .lock()
            .unwrap()
            .iter()
            .find(|url| url.contains("older") || url.contains("newer"))
            .cloned()
            .unwrap();
        hang.notify_waiters();
        for task in hung.into_iter().chain(queued) {
            assert!(task.await.unwrap().is_some());
        }
        assert!(
            first.contains("newer"),
            "the newest (visible) request goes first, got {first}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn transient_failures_expire_and_are_retried() {
        let images = Images::new(FakeFetch::default(), None);
        let flaky = "https://i.ytimg.com/flaky.jpg";
        let unavailable = "https://i.ytimg.com/unavailable.jpg";
        let missing = "https://i.ytimg.com/missing.jpg";
        let calls = || images.fetch.calls.load(Ordering::SeqCst);
        for url in [flaky, unavailable, missing] {
            assert!(images.get(url, 40, 40, 0.).await.is_none());
            assert!(images.get(url, 40, 40, 0.).await.is_none());
        }
        assert_eq!(calls(), 3, "failures are cached briefly");
        tokio::time::advance(Duration::from_secs(61)).await;
        for url in [flaky, unavailable, missing] {
            assert!(images.get(url, 40, 40, 0.).await.is_none());
        }
        assert_eq!(
            calls(),
            5,
            "network and 5xx failures are retried after a minute"
        );
        tokio::time::advance(Duration::from_secs(30 * 60)).await;
        assert!(images.get(missing, 40, 40, 0.).await.is_none());
        assert_eq!(calls(), 6, "permanent failures expire too");
    }

    type Release = Arc<(Mutex<bool>, std::sync::Condvar)>;

    /// A blocking hook that parks every `stage` call until released, counting arrivals.
    fn parking_hook(stage: &'static str) -> (BlockingHook, Arc<AtomicUsize>, Release) {
        let entered = Arc::new(AtomicUsize::new(0));
        let release: Release = Arc::default();
        let (count, gate) = (entered.clone(), release.clone());
        let hook: BlockingHook = Arc::new(move |current| {
            if current != stage {
                return;
            }
            count.fetch_add(1, Ordering::SeqCst);
            let (lock, ready) = &*gate;
            let released = lock.lock().unwrap();
            let _ = ready
                .wait_timeout_while(released, Duration::from_secs(5), |released| !*released)
                .unwrap();
        });
        (hook, entered, release)
    }

    fn release(gate: &Release) {
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
    }

    #[tokio::test]
    async fn downloaded_bytes_stay_bounded_while_decoders_lag() {
        let mut images = Images::new(FakeFetch::default(), None);
        let (hook, decoding, decoders) = parking_hook("decode");
        images.blocking_hook = Some(hook);
        let images = Arc::new(images);
        let tasks: Vec<_> = (0..(DOWNLOADS + DECODERS) * 3)
            .map(|n| {
                let images = images.clone();
                tokio::spawn(async move {
                    images
                        .get(&format!("https://i.ytimg.com/fake-{n}.jpg"), 40, 40, 0.)
                        .await
                })
            })
            .collect();
        wait_until(|| decoding.load(Ordering::SeqCst) == DECODERS).await;
        // Every other download would finish now if nothing held it back.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let response = png(8, 4).len();
        let buffered = images.fetch.calls.load(Ordering::SeqCst) * response;
        release(&decoders);
        for task in tasks {
            assert!(
                tokio::time::timeout(Duration::from_secs(5), task)
                    .await
                    .unwrap()
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(
            buffered,
            (DOWNLOADS + DECODERS) * response,
            "downloaded bytes held while decoders lag: one response per decoder and per \
             download slot, at most (DOWNLOADS + DECODERS) * MAX_DOWNLOAD"
        );
        assert_eq!(images.decoders.available_permits(), DECODERS);
        assert_eq!(images.downloads.state.lock().unwrap().active, 0);
    }

    #[tokio::test]
    async fn requester_joining_a_withdrawing_leader_still_gets_its_image() {
        // Same size joins the leader's decode; another size joins its download.
        for joiner_size in [40, 80] {
            let images = Arc::new(Images::new(FakeFetch::default(), None));
            let url = "https://i.ytimg.com/fake.jpg";
            let mut slots = hold_downloads(&images).await;
            let owner = Arc::new(());
            let interest = Interest::of(&owner);
            let leader_images = images.clone();
            let leader =
                tokio::spawn(async move { leader_images.get_for(url, 40, 40, 0., interest).await });
            wait_until(|| images.downloads.state.lock().unwrap().waiting.len() == 1).await;
            // The leader's requester leaves, and the next freed slot withdraws its wait...
            drop(owner);
            drop(slots.pop());
            // ...but before the leader runs again, a visible requester joins the same work.
            let viewer = Arc::new(());
            let joiner = images.get_for(url, joiner_size, joiner_size, 0., Interest::of(&viewer));
            let mut joiner = std::pin::pin!(joiner);
            tokio::select! {
                biased;
                _ = &mut joiner => panic!("the joiner should wait for the leader"),
                () = std::future::ready(()) => {}
            }
            fn joined<T>(flights: &Inflight<T>) -> bool {
                flights.lock().unwrap().values().any(|w| !w.is_empty())
            }
            assert!(joined(&images.decoding) || joined(&images.inflight));
            assert!(
                leader.await.unwrap().is_none(),
                "the leader's requester left"
            );
            let image = tokio::time::timeout(Duration::from_secs(2), joiner)
                .await
                .unwrap();
            assert!(
                image.is_some(),
                "{joiner_size}px: a visible requester that joined a withdrawing leader stays blank"
            );
            assert_eq!(images.fetch.calls.load(Ordering::SeqCst), 1);
            drop(viewer);
        }
    }

    #[tokio::test]
    async fn cache_readers_never_see_a_partial_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        let (hook, writing, writer) = parking_hook("write-partial");
        images.blocking_hook = Some(hook);
        assert!(images.get(OK, 40, 40, 0.).await.is_some());
        wait_until(|| writing.load(Ordering::SeqCst) == 1).await;
        // The write is half done; a reader of the cache entry races it now.
        let path = dir.path().join(file_key(&sized_url(OK, 40, 40).unwrap()));
        let seen = std::fs::read(&path).ok();
        release(&writer);
        images.settle().await;
        let full = png(8, 4);
        assert!(
            seen.as_ref().is_none_or(|seen| *seen == full),
            "a reader saw {} of {} bytes",
            seen.map_or(0, |seen| seen.len()),
            full.len()
        );
        assert_eq!(std::fs::read(&path).unwrap(), full);
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no partial file is left once the write completes"
        );
    }

    #[tokio::test]
    async fn interrupted_cache_write_leaves_no_image_and_is_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        let mut images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        images.blocking_hook = Some(Arc::new(|stage| {
            assert_ne!(
                stage, "write-partial",
                "simulated crash in the middle of a write"
            );
        }));
        assert!(images.get(OK, 40, 40, 0.).await.is_some());
        images.settle().await;
        let path = dir.path().join(file_key(&sized_url(OK, 40, 40).unwrap()));
        assert!(!path.exists(), "an interrupted write left a partial image");
        // A killed process leaves its partial file behind; the next start removes it.
        std::fs::write(
            dir.path().join(format!(".tmpstale{PARTIAL_SUFFIX}")),
            [0; 100],
        )
        .unwrap();
        let restarted = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        restarted.maintain().await;
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(restarted.disk_state.bytes.load(Ordering::SeqCst), 0);
        assert!(restarted.get(OK, 40, 40, 0.).await.is_some());
        assert_eq!(restarted.fetch.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn released_gate_slots_do_not_keep_the_gate_alive() {
        let gate = Gate::new(2);
        let first = gate.acquire(|| true).await.unwrap();
        let second = gate.acquire(|| true).await.unwrap();
        let queued = [true, false].map(|wanted| {
            let gate = gate.clone();
            tokio::spawn(async move { gate.acquire(move || wanted).await.is_some() })
        });
        wait_until(|| gate.state.lock().unwrap().waiting.len() == 2).await;
        // The withdrawn waiter is skipped and the slot is handed to the wanted one.
        drop(first);
        let [handed, withdrawn] = queued;
        assert!(handed.await.unwrap());
        assert!(!withdrawn.await.unwrap());
        drop(second);
        assert_eq!(gate.state.lock().unwrap().active, 0);
        assert_eq!(
            Arc::strong_count(&gate),
            1,
            "released slots must not leak references to their gate"
        );
    }

    #[tokio::test]
    async fn full_write_backlog_delivers_without_persisting() {
        let dir = tempfile::tempdir().unwrap();
        let images = Images::new(FakeFetch::default(), Some(dir.path().to_path_buf()));
        let backlog = PendingWrite::reserve(&images.writes, PENDING_WRITE_BYTES).unwrap();
        assert!(
            images.get(OK, 40, 40, 0.).await.is_some(),
            "delivered despite a full write backlog"
        );
        assert_eq!(
            images.writes.jobs.load(Ordering::SeqCst),
            1,
            "no write queued"
        );
        assert_eq!(
            images.writes.bytes.load(Ordering::SeqCst),
            PENDING_WRITE_BYTES
        );
        drop(backlog);
        images.settle().await;
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "an image over the write budget is not persisted"
        );
        // With room again, the next download is persisted.
        let other = "https://lh3.googleusercontent.com/fake-other";
        assert!(images.get(other, 40, 40, 0.).await.is_some());
        images.settle().await;
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

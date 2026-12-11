use gpui_kit::*;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use ytm_app_runtime::images::{Decoded, HttpFetch, Images, Interest};
type Key = (String, u32);
type Completion = (Key, std::sync::Weak<()>, Option<Decoded>);
pub const BUFFER_BUDGET: usize = 16 * 1024 * 1024;
/// Loaded thumbnails no longer painted stay uploaded, most recently painted first, so
/// scrolling back shows them at once instead of reloading them.
pub const WARM_BUDGET: usize = 8 * 1024 * 1024;
pub const WARM_MAX: usize = 256;
thread_local! {
    /// When each recent upload arrived, for its short first-appearance fade.
    static ARRIVED: RefCell<HashMap<ImageId, Instant>> = RefCell::default();
}
/// The arrival time of an upload made within the last second.
pub fn arrived(image: &RenderImage) -> Option<Instant> {
    ARRIVED.with_borrow(|arrived| arrived.get(&image.id).copied())
}

pub fn pixels(logical: f32, scale: f32) -> u32 {
    (logical * scale).ceil().clamp(1., 4096.) as u32
}
pub const MAX_VISIBLE: usize = 96;
pub fn folder_key(urls: &[String]) -> Option<String> {
    (!urls.is_empty()).then(|| {
        format!(
            "folder\n{}",
            urls.iter().take(4).cloned().collect::<Vec<_>>().join("\n")
        )
    })
}
struct Entry {
    owner: Arc<()>,
    task: tokio::task::JoinHandle<()>,
    image: Option<Arc<RenderImage>>,
    accent: Option<u32>,
    /// The fetch finished, with or without an image (a failed one keeps its placeholder).
    done: bool,
    /// The `retain` pass that last wanted this entry.
    last_used: u64,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.task.abort();
    }
}
pub struct Artwork {
    entries: HashMap<Key, Entry>,
    images: Arc<Images<HttpFetch>>,
    runtime: tokio::runtime::Handle,
    tx: async_channel::Sender<Completion>,
    /// The mini window's artwork, kept by every `retain` until replaced or unpinned.
    pinned: Option<Key>,
    pass: u64,
}
pub fn convert(decoded: &Decoded) -> Option<Arc<RenderImage>> {
    if decoded.rgba.len()
        != (decoded.width as usize)
            .checked_mul(decoded.height as usize)?
            .checked_mul(4)?
    {
        return None;
    }
    let mut bgra = decoded.rgba.to_vec();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(decoded.width, decoded.height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}
impl Artwork {
    #[cfg(test)]
    pub(crate) fn seed(&mut self, url: &str, size: u32) -> Arc<RenderImage> {
        let owner = Arc::new(());
        self.entries.insert(
            (url.into(), size),
            Entry {
                owner: owner.clone(),
                task: self.runtime.spawn(std::future::pending()),
                image: None,
                accent: None,
                done: false,
                last_used: self.pass,
            },
        );
        self.apply(
            (url.into(), size),
            Arc::downgrade(&owner),
            Some(Decoded::from_rgba(
                &vec![255; size as usize * size as usize * 4],
                size,
                size,
            )),
        );
        self.image(url, size).unwrap()
    }
    pub fn new(
        images: Arc<Images<HttpFetch>>,
        runtime: tokio::runtime::Handle,
    ) -> (Self, async_channel::Receiver<Completion>) {
        let (tx, rx) = async_channel::bounded(1);
        (
            Self {
                entries: HashMap::new(),
                images,
                runtime,
                tx,
                pinned: None,
                pass: 0,
            },
            rx,
        )
    }
    /// Keeps `key` loaded alongside whatever the main window retains; the previous pin is
    /// released. The hidden main window does not render, so its retain cannot fetch this.
    pub fn pin(&mut self, key: Option<Key>, window: &mut Window, cx: &mut App) {
        // `clear` drops entries but keeps the pin, so an unchanged key whose entry is gone
        // must be retained again (P117C-R1-001).
        if self.pinned == key && key.as_ref().is_none_or(|k| self.entries.contains_key(k)) {
            return;
        }
        let old = std::mem::replace(&mut self.pinned, key);
        let kept: Vec<Key> = self
            .entries
            .keys()
            .filter(|k| Some(*k) != old.as_ref())
            .cloned()
            .collect();
        self.retain(&kept, window, cx);
    }
    pub fn unpin(&mut self) {
        self.pinned = None;
    }
    pub fn retain(&mut self, wanted: &[Key], window: &mut Window, cx: &mut App) {
        let mut budget = BUFFER_BUDGET;
        let mut wanted_keys = Vec::new();
        for key in self.pinned.iter().chain(wanted) {
            let bytes = key.1 as usize * key.1 as usize * 4;
            if wanted_keys.len() < MAX_VISIBLE && bytes <= budget && !wanted_keys.contains(key) {
                budget -= bytes;
                wanted_keys.push(key.clone());
            }
        }
        self.pass += 1;
        let pass = self.pass;
        let wanted_set: HashSet<&Key> = wanted_keys.iter().collect();
        let (mut warm, mut warm_bytes) = (0, 0);
        for (key, entry) in &mut self.entries {
            if wanted_set.contains(key) {
                entry.last_used = pass;
            } else if entry.image.is_some() {
                warm += 1;
                warm_bytes += key.1 as usize * key.1 as usize * 4;
            }
        }
        // Over either warm bound, keep the most recently painted entries up to three quarters
        // of both, so eviction (and its sort) runs only now and then. Decisions are per entry;
        // ties (one pass paints many) break on the key, so both bounds hold after every pass.
        let mut warm_kept: Option<HashSet<Key>> = None;
        if warm > WARM_MAX || warm_bytes > WARM_BUDGET {
            let mut by_age: Vec<_> = self
                .entries
                .iter()
                .filter(|(key, entry)| entry.image.is_some() && !wanted_set.contains(key))
                .map(|(key, entry)| (std::cmp::Reverse(entry.last_used), key))
                .collect();
            by_age.sort_unstable();
            let (mut kept, mut bytes) = (HashSet::new(), 0);
            for (_, key) in by_age {
                let size = key.1 as usize * key.1 as usize * 4;
                if kept.len() >= WARM_MAX * 3 / 4 || bytes + size > WARM_BUDGET * 3 / 4 {
                    break;
                }
                bytes += size;
                kept.insert(key.clone());
            }
            warm_kept = Some(kept);
        }
        self.entries.retain(|url, entry| {
            if wanted_set.contains(url)
                || (entry.image.is_some() && warm_kept.as_ref().is_none_or(|k| k.contains(url)))
            {
                return true;
            }
            if let Some(image) = entry.image.take() {
                cx.drop_image(image, Some(window));
            }
            false
        });
        for key in &wanted_keys {
            let (url, pixels) = key;
            if url.len() > 8192 || self.entries.contains_key(key) {
                continue;
            }
            let owner = Arc::new(());
            let interest = Interest::of(&owner);
            let weak = Arc::downgrade(&owner);
            let images = self.images.clone();
            let tx = self.tx.clone();
            let requested = key.clone();
            let pixels = *pixels;
            let task = self.runtime.spawn(async move {
                let decoded = if let Some(urls) = requested.0.strip_prefix("folder\n") {
                    let urls: Vec<String> = urls.lines().take(4).map(str::to_owned).collect();
                    let tile_px = if urls.len() == 1 {
                        pixels
                    } else {
                        pixels.div_ceil(2)
                    };
                    let tiles = ytm_app_runtime::folder_artwork::fetch_tiles(
                        &images, &urls, tile_px, interest,
                    )
                    .await;
                    (!tiles.iter().all(Option::is_none))
                        .then(|| ytm_app_runtime::folder_artwork::compose(&tiles, pixels))
                } else {
                    images
                        .get_for(&requested.0, pixels, pixels, 0., interest)
                        .await
                };
                let _ = tx.send((requested, weak, decoded)).await;
            });
            self.entries.insert(
                key.clone(),
                Entry {
                    owner,
                    task,
                    image: None,
                    accent: None,
                    done: false,
                    last_used: pass,
                },
            );
        }
    }
    pub fn apply(
        &mut self,
        url: Key,
        owner: std::sync::Weak<()>,
        decoded: Option<Decoded>,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(&url) else {
            return false;
        };
        if !owner.ptr_eq(&Arc::downgrade(&entry.owner)) {
            return false;
        }
        entry.done = true;
        entry.accent = decoded.as_ref().and_then(|d| d.accent);
        entry.image = decoded.as_ref().and_then(convert);
        if let Some(image) = &entry.image {
            let now = Instant::now();
            ARRIVED.with_borrow_mut(|arrived| {
                arrived.retain(|_, at| now - *at < Duration::from_secs(1));
                arrived.insert(image.id, now);
            });
        }
        tracing::debug!(
            loaded = entry.image.is_some(),
            entries = self.entries.len(),
            cpu_image_bytes = self
                .entries
                .values()
                .filter_map(|e| e.image.as_ref())
                .map(|i| i.as_bytes(0).map_or(0, |b| b.len()))
                .sum::<usize>(),
            requested_bytes = self
                .entries
                .keys()
                .map(|(_, p)| *p as usize * *p as usize * 4)
                .sum::<usize>(),
            "GPUI artwork completed"
        );
        true
    }
    /// The accent of any loaded variant of `url`, the smallest first, so the hidden main
    /// window's 48 px variant and the mini's 64 px variant both resolve it (P117C-R1-004).
    pub fn accent(&self, url: &str) -> Option<u32> {
        self.entries
            .iter()
            .filter(|((u, _), e)| u == url && e.accent.is_some())
            .min_by_key(|((_, px), _)| *px)
            .and_then(|(_, e)| e.accent)
    }
    #[cfg(test)]
    pub(crate) fn has(&self, url: &str, pixels: u32) -> bool {
        self.entries.contains_key(&(url.to_owned(), pixels))
    }
    #[cfg(test)]
    pub(crate) fn seed_accent(&mut self, url: &str, size: u32, accent: Option<u32>) {
        self.seed(url, size);
        if let Some(e) = self.entries.get_mut(&(url.to_owned(), size)) {
            e.accent = accent;
        }
    }
    /// Whether this variant's fetch has finished, loaded or failed.
    pub fn settled(&self, url: &str, pixels: u32) -> bool {
        self.entries
            .get(&(url.to_owned(), pixels))
            .is_some_and(|e| e.done)
    }
    pub fn image(&self, url: &str, pixels: u32) -> Option<Arc<RenderImage>> {
        self.entries.get(&(url.to_owned(), pixels))?.image.clone()
    }
    pub fn clear(&mut self, cx: &mut App) {
        for (_, mut entry) in self.entries.drain() {
            if let Some(image) = entry.image.take() {
                cx.drop_image(image, None);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Artwork, Entry, convert};
    use std::sync::Arc;
    use ytm_app_runtime::images::Decoded;
    #[gpui_kit::test]
    fn variants_reuse_uploads_and_evict_with_a_byte_budget(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (mut art, _) = Artwork::new(
            Arc::new(ytm_app_runtime::images::Images::new(
                ytm_app_runtime::images::HttpFetch::new(),
                None,
            )),
            rt.handle().clone(),
        );
        let (_, cx) = cx.add_window_view(|_, _| gpui_kit::Empty);
        assert_eq!(super::pixels(140., 1.75), 245);
        let key = ("invalid:synthetic".to_string(), 140);
        cx.update(|w, cx| art.retain(std::slice::from_ref(&key), w, cx));
        let owner = Arc::downgrade(&art.entries[&key].owner);
        let decoded = Decoded::from_rgba(&vec![255; 140 * 140 * 4], 140, 140);
        assert!(art.apply(key.clone(), owner.clone(), Some(decoded)));
        let uploaded = art.image(&key.0, 140).unwrap();
        cx.update(|w, cx| art.retain(std::slice::from_ref(&key), w, cx));
        assert!(Arc::ptr_eq(&uploaded, &art.image(&key.0, 140).unwrap()));
        let wanted = (0..100)
            .map(|i| (format!("invalid:{i}"), 1024))
            .collect::<Vec<_>>();
        cx.update(|w, cx| art.retain(&wanted, w, cx));
        // Four wanted fit the byte budget; the loaded, no longer painted variant stays warm.
        assert_eq!(art.entries.len(), 5);
        assert!(Arc::ptr_eq(&uploaded, &art.image(&key.0, 140).unwrap()));
        // Unloaded requests that are no longer wanted are dropped (their fetch is aborted).
        cx.update(|w, cx| art.retain(&[], w, cx));
        assert_eq!(art.entries.len(), 1);
        assert!(art.apply(key.clone(), owner, None));
        assert!(art.image(&key.0, 140).is_none());
        cx.update(|w, cx| art.retain(&[], w, cx));
        assert!(art.entries.is_empty());
    }
    #[gpui_kit::test]
    fn warm_thumbnails_are_bounded_and_evicted_oldest_first(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (mut art, _) = Artwork::new(
            Arc::new(ytm_app_runtime::images::Images::new(
                ytm_app_runtime::images::HttpFetch::new(),
                None,
            )),
            rt.handle().clone(),
        );
        let (_, cx) = cx.add_window_view(|_, _| gpui_kit::Empty);
        // Paint thumbnails one screen at a time, as a long scroll does.
        let mut pages = Vec::new();
        for page in 0..40 {
            let keys: Vec<_> = (0..10)
                .map(|i| (format!("invalid:{page}:{i}"), 96))
                .collect();
            cx.update(|w, cx| art.retain(&keys, w, cx));
            for key in &keys {
                let owner = Arc::downgrade(&art.entries[key].owner);
                let decoded = Decoded::from_rgba(&vec![255; 96 * 96 * 4], 96, 96);
                assert!(art.apply(key.clone(), owner, Some(decoded)));
            }
            pages.push(keys);
        }
        cx.update(|w, cx| art.retain(&[], w, cx));
        assert!(art.entries.len() <= super::WARM_MAX);
        let bytes: usize = art
            .entries
            .keys()
            .map(|(_, p)| *p as usize * *p as usize * 4)
            .sum();
        assert!(bytes <= super::WARM_BUDGET);
        // The most recently painted screens are still uploaded; the oldest are gone.
        assert!(pages[39].iter().all(|(u, p)| art.image(u, *p).is_some()));
        assert!(pages[0].iter().all(|(u, _)| !art.has(u, 96)));
    }
    /// LS-R1-005: one pass that paints many thumbnails ties on age; when they all turn warm
    /// the tie crosses a bound, and eviction must still honour both limits, deterministically.
    #[gpui_kit::test]
    fn warm_eviction_holds_both_bounds_across_a_tie(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (mut art, _) = Artwork::new(
            Arc::new(ytm_app_runtime::images::Images::new(
                ytm_app_runtime::images::HttpFetch::new(),
                None,
            )),
            rt.handle().clone(),
        );
        let (_, cx) = cx.add_window_view(|_, _| gpui_kit::Empty);
        // One pass of 9 x 1 MiB crosses the byte bound; passes of 96, 96 and 90 small ones
        // (oldest first) cross the count bound inside the oldest tied pass.
        for (passes, px) in [(&[9][..], 512), (&[96, 96, 90][..], 16)] {
            let mut oldest = Vec::new();
            for (pass, &count) in passes.iter().enumerate() {
                let keys: Vec<_> = (0..count)
                    .map(|i| (format!("invalid:{px}:{pass}:{i:03}"), px))
                    .collect();
                cx.update(|w, cx| art.retain(&keys, w, cx));
                for key in &keys {
                    let owner = Arc::downgrade(&art.entries[key].owner);
                    let rgba = vec![255; px as usize * px as usize * 4];
                    let decoded = Decoded::from_rgba(&rgba, px, px);
                    assert!(art.apply(key.clone(), owner, Some(decoded)));
                }
                if pass == 0 {
                    oldest = keys;
                }
            }
            cx.update(|w, cx| art.retain(&[], w, cx));
            let keys = oldest;
            let count = keys.len();
            let bytes: usize = art
                .entries
                .keys()
                .map(|(_, p)| *p as usize * *p as usize * 4)
                .sum();
            assert!(
                art.entries.len() <= super::WARM_MAX,
                "{px}: {}",
                art.entries.len()
            );
            assert!(bytes <= super::WARM_BUDGET, "{px}: {bytes}");
            // The tie breaks on the key: the first keys of the newest pass are kept.
            assert!(art.has(&keys[0].0, px));
            assert!(!art.has(&keys[count - 1].0, px));
        }
    }
    #[gpui_kit::test]
    fn a_cleared_pin_is_requested_again_under_the_same_key(cx: &mut gpui_kit::TestAppContext) {
        // P117C-R1-001: a page visit or account change clears entries while the mini's
        // pinned key stays the same; the next mini frame must request it again.
        cx.update(gpui_kit::init);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (mut art, _) = Artwork::new(
            Arc::new(ytm_app_runtime::images::Images::new(
                ytm_app_runtime::images::HttpFetch::new(),
                None,
            )),
            rt.handle().clone(),
        );
        let (_, cx) = cx.add_window_view(|_, _| gpui_kit::Empty);
        let key = ("invalid:mini".to_string(), 64);
        cx.update(|w, cx| art.pin(Some(key.clone()), w, cx));
        assert!(art.has(&key.0, 64));
        cx.update(|_, cx| art.clear(cx));
        assert!(!art.has(&key.0, 64));
        cx.update(|w, cx| art.pin(Some(key.clone()), w, cx));
        assert!(art.has(&key.0, 64));
        // An unchanged, present pin does not touch other entries.
        cx.update(|w, cx| art.retain(&[("invalid:row".into(), 40)], w, cx));
        cx.update(|w, cx| art.pin(Some(key.clone()), w, cx));
        assert!(art.has("invalid:row", 40) && art.has(&key.0, 64));
    }
    #[test]
    fn a_late_completion_cannot_replace_a_recycled_request_for_the_same_url() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (mut artwork, _) = Artwork::new(
            Arc::new(ytm_app_runtime::images::Images::new(
                ytm_app_runtime::images::HttpFetch::new(),
                None,
            )),
            runtime.handle().clone(),
        );
        let old = Arc::new(());
        let current = Arc::new(());
        artwork.entries.insert(
            ("url".into(), 1),
            Entry {
                owner: current.clone(),
                task: runtime.spawn(std::future::pending()),
                image: None,
                accent: None,
                done: false,
                last_used: 0,
            },
        );
        let decoded = Decoded {
            width: 1,
            height: 1,
            rgba: Arc::from([255, 0, 0, 255]),
            accent: None,
        };
        assert!(!artwork.apply(
            ("url".into(), 1),
            Arc::downgrade(&old),
            Some(decoded.clone())
        ));
        assert!(artwork.image("url", 1).is_none());
        assert!(artwork.apply(("url".into(), 1), Arc::downgrade(&current), Some(decoded)));
        assert!(artwork.image("url", 1).is_some());
    }
    #[test]
    fn straight_rgba_becomes_straight_bgra_without_double_premultiplication() {
        let decoded = Decoded {
            width: 1,
            height: 1,
            rgba: Arc::from([255, 40, 10, 128]),
            accent: None,
        };
        assert_eq!(
            convert(&decoded).unwrap().as_bytes(0).unwrap(),
            &[10, 40, 255, 128]
        );
    }
}

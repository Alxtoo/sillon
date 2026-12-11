//! Renderer-neutral folder mosaics using the bounded image store.
use crate::images::Decoded;

pub async fn fetch_tiles<F: crate::images::Fetch>(
    images: &crate::images::Images<F>,
    urls: &[String],
    tile_px: u32,
    interest: crate::images::Interest,
) -> Vec<Option<Decoded>> {
    // Concurrent within the store's global download and decode bounds.
    let tile = |index: usize| {
        let interest = interest.clone();
        async move {
            match urls.get(index) {
                Some(url) => images.get_for(url, tile_px, tile_px, 0., interest).await,
                None => None,
            }
        }
    };
    let (a, b, c, d) = tokio::join!(tile(0), tile(1), tile(2), tile(3));
    let mut tiles = vec![a, b, c, d];
    tiles.truncate(urls.len().min(4));
    tiles
}
pub fn compose(tiles: &[Option<Decoded>], px: u32) -> Decoded {
    let mut rgba = vec![0; (px * px * 4) as usize];
    let side = if tiles.len() == 1 { px } else { px.div_ceil(2) };
    for (index, tile) in tiles.iter().take(4).enumerate() {
        let Some(tile) = tile else {
            continue;
        };
        let (ox, oy) = ((index as u32 % 2) * side, (index as u32 / 2) * side);
        for y in 0..tile.height.min(px.saturating_sub(oy)) {
            for x in 0..tile.width.min(px.saturating_sub(ox)) {
                let dst = (((oy + y) * px + ox + x) * 4) as usize;
                let src = ((y * tile.width + x) * 4) as usize;
                rgba[dst..dst + 4].copy_from_slice(&tile.rgba[src..src + 4]);
            }
        }
    }
    Decoded {
        width: px,
        height: px,
        rgba: rgba.into(),
        accent: None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::Ordering};
    #[test]
    fn four_members_and_failed_artwork_have_bounded_tiles() {
        let tiles: Vec<_> = (1..=4)
            .map(|n| Some(Decoded::from_rgba(&[n, 0, 0, 255].repeat(4), 2, 2)))
            .collect();
        let result = compose(&tiles, 3);
        let pixels = &result.rgba;
        assert_eq!(pixels[0], 1);
        assert_eq!(pixels[2 * 4], 2);
        assert_eq!(pixels[6 * 4], 3);
        assert_eq!(pixels[8 * 4], 4);
        assert!(
            compose(&[None], 2)
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[3] == 0)
        );
    }

    struct GatedFetch(Arc<(std::sync::atomic::AtomicUsize, tokio::sync::Notify)>);

    impl crate::images::Fetch for GatedFetch {
        async fn get(&self, _url: &str) -> Result<Vec<u8>, crate::images::FetchError> {
            self.0.0.fetch_add(1, Ordering::SeqCst);
            self.0.1.notified().await;
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]))
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            Ok(out.into_inner())
        }
    }

    #[tokio::test]
    async fn folder_tiles_are_fetched_concurrently() {
        let shared = Arc::new((
            std::sync::atomic::AtomicUsize::new(0),
            tokio::sync::Notify::new(),
        ));
        let images = Arc::new(crate::images::Images::new(GatedFetch(shared.clone()), None));
        let urls: Vec<String> = (0..4)
            .map(|n| format!("https://i.ytimg.com/vi/synthetic/tile-{n}.jpg"))
            .collect();
        let task = tokio::spawn({
            let images = images.clone();
            async move { fetch_tiles(&images, &urls, 20, Default::default()).await }
        });
        let started = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while shared.0.load(Ordering::SeqCst) < 4 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        shared.1.notify_waiters();
        assert!(started.is_ok(), "all four tiles download at once");
        let tiles = task.await.unwrap();
        assert_eq!(tiles.len(), 4);
        assert!(tiles.iter().all(Option::is_some));
    }
}

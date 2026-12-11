//! Browse/library data with a page cache: read cached pages instantly, fetch to refresh.

use std::future::Future;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::bridge::{BridgeError, BridgeHandle, DEFAULT_TIMEOUT, ErrorKind};
use crate::browse::*;
use crate::page_cache::{Cached, PageCache};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PageRequest {
    Home,
    Library(LibrarySection),
    History,
    Playlist(String),
    Album(String),
    Artist(String),
    Shelf { id: String, params: Option<String> },
}

impl PageRequest {
    pub fn cache_key(&self) -> String {
        match self {
            Self::Home => "home".into(),
            Self::Library(s) => format!("library:{}", s.as_str()),
            Self::History => "history".into(),
            Self::Playlist(id) => format!("playlist:{}", id.strip_prefix("VL").unwrap_or(id)),
            Self::Album(id) => format!("album:{id}"),
            Self::Artist(id) => format!("artist:{id}"),
            Self::Shelf { id, params } => format!("shelf:{id}:{}", params.as_deref().unwrap_or("")),
        }
    }

    pub fn method(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Library(_) => "library",
            Self::History => "library.history",
            Self::Playlist(_) => "playlist",
            Self::Album(_) => "album",
            Self::Artist(_) => "artist",
            Self::Shelf { .. } => "shelf",
        }
    }

    pub fn params(&self) -> Value {
        match self {
            Self::Shelf { id, params } => {
                let mut payload = json!({ "id": id });
                if let Some(params) = params {
                    payload["params"] = json!(params);
                }
                payload
            }
            Self::Home | Self::History => json!({}),
            Self::Library(s) => json!({ "section": s.as_str() }),
            Self::Playlist(id) | Self::Album(id) | Self::Artist(id) => json!({ "id": id }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BrowseError {
    #[error("this list has moved on; reload the page")]
    CursorExpired,
    #[error("signed out")]
    SignedOut,
    #[error("unexpected data from the bridge: {0}")]
    Decode(String),
    #[error(transparent)]
    Bridge(BridgeError),
}

impl From<BridgeError> for BrowseError {
    fn from(e: BridgeError) -> Self {
        match e.kind() {
            ErrorKind::CursorExpired => Self::CursorExpired,
            ErrorKind::AuthExpired => Self::SignedOut,
            _ => Self::Bridge(e),
        }
    }
}

pub trait BrowseSource: Send + Sync + 'static {
    fn call(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, BridgeError>> + Send;
}

impl BrowseSource for BridgeHandle {
    fn call(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, BridgeError>> + Send {
        BridgeHandle::call::<Value>(self, method, params, DEFAULT_TIMEOUT)
    }
}

pub struct Browse<S> {
    source: S,
    cache: PageCache,
}

fn decode<T: DeserializeOwned>(v: Value) -> Result<T, BrowseError> {
    // Serde's display text can quote untrusted response values.
    serde_json::from_value(v)
        .map_err(|e| BrowseError::Decode(format!("unexpected response type ({:?})", e.classify())))
}

impl<S: BrowseSource> Browse<S> {
    pub fn new(source: S, cache: PageCache) -> Self {
        Self { source, cache }
    }

    pub fn cached<T: DeserializeOwned>(&self, req: &PageRequest) -> Option<Cached<T>> {
        self.cache.get(&req.cache_key())
    }

    pub async fn fetch<T: Paged + Serialize + DeserializeOwned + Clone>(
        &self,
        req: &PageRequest,
    ) -> Result<T, BrowseError> {
        let key = req.cache_key();
        let generation = self.cache.generation(&key);
        let bridge = std::time::Instant::now();
        let response = self.source.call(req.method(), req.params()).await?;
        let bridge_ms = bridge.elapsed().as_millis() as u64;
        let mapping = std::time::Instant::now();
        let page: T = decode(response)?;
        let decode_ms = mapping.elapsed().as_millis() as u64;
        let written = std::time::Instant::now();
        if let Some(generation) = generation {
            self.cache
                .put_if_generation(&key, &page.clone().without_cursor(), generation);
        }
        tracing::info!(target: "browse_perf", bridge_ms, decode_ms, cached = generation.is_some(), cache_write_ms = written.elapsed().as_millis() as u64, "page fetched by the bridge");
        Ok(page)
    }

    pub async fn search(&self, query: &str) -> Result<SearchPage, BrowseError> {
        decode(
            self.source
                .call("search", json!({ "query": query }))
                .await?,
        )
    }

    pub async fn search_filtered(
        &self,
        query: &str,
        filter: SearchFilter,
    ) -> Result<ItemList, BrowseError> {
        decode(
            self.source
                .call(
                    "search",
                    json!({ "query": query, "filter": filter.as_str() }),
                )
                .await?,
        )
    }

    pub async fn suggestions(&self, query: &str) -> Result<Suggestions, BrowseError> {
        decode(
            self.source
                .call("search.suggestions", json!({ "query": query }))
                .await?,
        )
    }

    pub async fn more(&self, cursor: &str) -> Result<MorePage, BrowseError> {
        decode(
            self.source
                .call("more", json!({ "cursor": cursor }))
                .await?,
        )
    }

    pub async fn like_status(&self, video_id: &str) -> Result<Option<LikeStatus>, BrowseError> {
        let reply: LikeStatusReply = decode(
            self.source
                .call("track.like_status", json!({ "video_id": video_id }))
                .await?,
        )?;
        Ok(reply.status)
    }

    pub async fn like(&self, video_id: &str) -> Result<(), BrowseError> {
        self.source
            .call("like", json!({ "video_id": video_id }))
            .await?;
        self.invalidate_likes();
        Ok(())
    }

    pub async fn unlike(&self, video_id: &str) -> Result<(), BrowseError> {
        self.source
            .call("unlike", json!({ "video_id": video_id }))
            .await?;
        self.invalidate_likes();
        Ok(())
    }

    fn invalidate(&self, key: &str) {
        self.cache.invalidate(key);
    }

    fn invalidate_likes(&self) {
        self.invalidate(&PageRequest::Library(LibrarySection::Songs).cache_key());
        self.invalidate(&PageRequest::Playlist("LM".into()).cache_key());
    }

    pub async fn playlist_create(
        &self,
        title: &str,
        video_ids: &[String],
    ) -> Result<String, BrowseError> {
        let v = self
            .source
            .call(
                "playlist.create",
                json!({ "title": title, "video_ids": video_ids }),
            )
            .await?;
        self.invalidate(&PageRequest::Library(LibrarySection::Playlists).cache_key());
        v.get("playlist_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| BrowseError::Decode("missing playlist_id".into()))
    }

    pub async fn playlist_add(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        allow_duplicates: bool,
    ) -> Result<(), BrowseError> {
        let mut params = json!({ "playlist_id": playlist_id, "video_ids": video_ids });
        if allow_duplicates {
            params["allow_duplicates"] = json!(true);
        }
        self.source.call("playlist.add", params).await?;
        self.invalidate(&PageRequest::Playlist(playlist_id.into()).cache_key());
        Ok(())
    }

    pub async fn playlist_remove(
        &self,
        playlist_id: &str,
        entries: &[(String, String)],
    ) -> Result<(), BrowseError> {
        let entries: Vec<Value> = entries
            .iter()
            .map(|(v, s)| json!({ "video_id": v, "set_video_id": s }))
            .collect();
        self.source
            .call(
                "playlist.remove",
                json!({ "playlist_id": playlist_id, "entries": entries }),
            )
            .await?;
        self.invalidate(&PageRequest::Playlist(playlist_id.into()).cache_key());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{BridgeError, ErrorKind};
    use crate::{db::Db, page_cache::PageCache};
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };
    #[derive(Default)]
    struct FakeSource {
        answers: Mutex<HashMap<&'static str, Result<Value, ErrorKind>>>,
        calls: Mutex<Vec<(&'static str, Value)>>,
    }
    impl FakeSource {
        fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }
        fn answer(&self, method: &'static str, value: Value) {
            self.answers.lock().unwrap().insert(method, Ok(value));
        }
        fn fail(&self, method: &'static str, kind: ErrorKind) {
            self.answers.lock().unwrap().insert(method, Err(kind));
        }
    }
    impl BrowseSource for Arc<FakeSource> {
        async fn call(&self, method: &'static str, params: Value) -> Result<Value, BridgeError> {
            self.calls.lock().unwrap().push((method, params));
            self.answers
                .lock()
                .unwrap()
                .get(method)
                .expect("scripted method")
                .clone()
                .map_err(|kind| BridgeError::Remote {
                    kind,
                    message: "fake".into(),
                    retryable: false,
                })
        }
    }
    #[tokio::test]
    async fn like_status_decodes_and_is_never_cached() {
        let src = FakeSource::new();
        let db = Arc::new(Db::open_in_memory().unwrap());
        let browse = Browse::new(src.clone(), PageCache::new(db, "none"));
        src.answer("track.like_status", json!({ "status": null }));
        assert_eq!(browse.like_status("aaaaaaaaaaa").await.unwrap(), None);
        src.answer("track.like_status", json!({ "status": "LIKE" }));
        assert_eq!(
            browse.like_status("aaaaaaaaaaa").await.unwrap(),
            Some(LikeStatus::Like)
        );
        src.answer("track.like_status", json!({ "status": "INDIFFERENT" }));
        assert_eq!(
            browse.like_status("aaaaaaaaaaa").await.unwrap(),
            Some(LikeStatus::Indifferent)
        );
        assert_eq!(
            *src.calls.lock().unwrap(),
            vec![("track.like_status", json!({ "video_id": "aaaaaaaaaaa" })); 3]
        );
    }

    #[tokio::test]
    async fn malformed_page_errors_do_not_expose_response_values() {
        for value in [
            ["SAPISID", "=fake-value"].concat(),
            ["https://", "googlevideo.com/videoplayback?", "sig=", "fake"].concat(),
        ] {
            let src = FakeSource::new();
            src.answer(
                "home",
                json!({"shelves": [{"title": "test", "items": [{"kind": value}]}]}),
            );
            let b = Browse::new(
                src,
                PageCache::new(Arc::new(Db::open_in_memory().unwrap()), "none"),
            );
            let error = b.fetch::<HomePage>(&PageRequest::Home).await.unwrap_err();
            assert!(matches!(error, BrowseError::Decode(_)));
            assert!(
                !error.to_string().contains(&value),
                "decode diagnostic must omit payload values"
            );
        }
    }

    #[tokio::test]
    async fn fetch_caches_without_cursor_and_returns_it() {
        let src = FakeSource::new();
        src.answer(
            "home",
            json!({ "shelves": [], "cursor": "0123456789abcdef" }),
        );
        let b = Browse::new(
            src.clone(),
            PageCache::new(Arc::new(Db::open_in_memory().unwrap()), "none"),
        );
        assert!(b.cached::<HomePage>(&PageRequest::Home).is_none());
        let fresh: HomePage = b.fetch(&PageRequest::Home).await.unwrap();
        assert_eq!(fresh.cursor.as_deref(), Some("0123456789abcdef"));
        let cached = b.cached::<HomePage>(&PageRequest::Home).unwrap();
        assert_eq!(cached.value.cursor, None);
    }

    // Review Focus 3
    #[tokio::test]
    async fn undecodable_cache_entry_is_dropped() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let b = Browse::new(FakeSource::new(), PageCache::new(db.clone(), "none"));
        for body in ["{\"shelves\": \"not a list\"}", "not json"] {
            db.cache_put("home", body, 1).unwrap();
            assert!(b.cached::<HomePage>(&PageRequest::Home).is_none());
            assert!(
                db.cache_get("home", 2).unwrap().is_none(),
                "bad entry deleted"
            );
        }
    }

    #[tokio::test]
    async fn playlist_add_includes_duplicate_option_only_when_true() {
        for allow_duplicates in [false, true] {
            let src = FakeSource::new();
            src.answer("playlist.add", json!({"ok": true}));
            let db = Arc::new(Db::open_in_memory().unwrap());
            let b = Browse::new(src.clone(), PageCache::new(db.clone(), "none"));
            db.cache_put("playlist:PLx", "{}", 1).unwrap();
            b.playlist_add(
                "VLPLx",
                &["aaaaaaaaaaa".into(), "aaaaaaaaaaa".into()],
                allow_duplicates,
            )
            .await
            .unwrap();
            let mut expected =
                json!({"playlist_id": "VLPLx", "video_ids": ["aaaaaaaaaaa", "aaaaaaaaaaa"]});
            if allow_duplicates {
                expected["allow_duplicates"] = json!(true);
            }
            assert_eq!(*src.calls.lock().unwrap(), vec![("playlist.add", expected)]);
            assert!(db.cache_get("playlist:PLx", 2).unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn mutations_invalidate_affected_pages() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let _cache = PageCache::new(db.clone(), "none");
        for key in [
            "library:songs",
            "playlist:LM",
            "playlist:PLx",
            "library:playlists",
            "home",
        ] {
            db.cache_put(key, "{}", 1).unwrap();
        }
        let src = FakeSource::new();
        for m in ["like", "playlist.add", "playlist.create"] {
            src.answer(m, json!({ "ok": true, "playlist_id": "PLnew" }));
        }
        let b = Browse::new(src.clone(), PageCache::new(db.clone(), "none"));
        b.like("aaaaaaaaaaa").await.unwrap();
        assert!(db.cache_get("library:songs", 2).unwrap().is_none());
        assert!(db.cache_get("playlist:LM", 2).unwrap().is_none());
        b.playlist_add("PLx", &["aaaaaaaaaaa".into()], false)
            .await
            .unwrap();
        assert!(db.cache_get("playlist:PLx", 2).unwrap().is_none());
        assert_eq!(
            b.playlist_create("New", &["aaaaaaaaaaa".into()])
                .await
                .unwrap(),
            "PLnew"
        );
        assert_eq!(
            *src.calls.lock().unwrap(),
            vec![
                ("like", json!({"video_id": "aaaaaaaaaaa"})),
                (
                    "playlist.add",
                    json!({"playlist_id": "PLx", "video_ids": ["aaaaaaaaaaa"]})
                ),
                (
                    "playlist.create",
                    json!({"title": "New", "video_ids": ["aaaaaaaaaaa"]})
                ),
            ]
        );
        assert!(db.cache_get("library:playlists", 2).unwrap().is_none());
        assert!(
            db.cache_get("home", 2).unwrap().is_some(),
            "unrelated pages stay"
        );
    }

    #[tokio::test]
    async fn bridge_errors_map_to_browse_errors() {
        let src = FakeSource::new();
        src.fail("more", ErrorKind::CursorExpired);
        src.fail("home", ErrorKind::AuthExpired);
        let b = Browse::new(
            src,
            PageCache::new(Arc::new(Db::open_in_memory().unwrap()), "none"),
        );
        assert!(matches!(
            b.more("0123456789abcdef").await,
            Err(BrowseError::CursorExpired)
        ));
        assert!(matches!(
            b.fetch::<HomePage>(&PageRequest::Home).await,
            Err(BrowseError::SignedOut)
        ));
    }

    #[test]
    fn page_requests_have_stable_keys_and_calls() {
        assert_eq!(PageRequest::Home.cache_key(), "home");
        assert_eq!(
            PageRequest::Library(LibrarySection::Songs).cache_key(),
            "library:songs"
        );
        assert_eq!(
            PageRequest::Playlist("PLx".into()).cache_key(),
            "playlist:PLx"
        );
        assert_eq!(PageRequest::History.method(), "library.history");
        assert_eq!(
            PageRequest::Album("MPREb_x".into()).params(),
            json!({ "id": "MPREb_x" })
        );
    }

    #[tokio::test]
    async fn persisted_body_has_no_cursors() {
        let db = Arc::new(Db::open_in_memory().unwrap());
        let src = FakeSource::new();
        src.answer("home", json!({"shelves": [{"title": "test", "items": [], "more": {"kind": "cursor", "cursor": "nested-test-cursor"}}], "cursor": "top-test-cursor"}));
        let b = Browse::new(src, PageCache::new(db.clone(), "none"));
        let fresh: HomePage = b.fetch(&PageRequest::Home).await.unwrap();
        assert!(fresh.cursor.is_some());
        assert!(fresh.shelves[0].more.is_some());
        let body = db.cache_get("home", 2).unwrap().unwrap().0;
        assert!(!body.contains("nested-test-cursor"));
        assert!(!body.contains("top-test-cursor"));
    }

    #[tokio::test]
    async fn playlist_aliases_invalidate_in_both_directions() {
        for (fetch_id, mutation_id) in [("PLx", "VLPLx"), ("VLPLx", "PLx")] {
            for method in ["playlist.add", "playlist.remove"] {
                let db = Arc::new(Db::open_in_memory().unwrap());
                let src = FakeSource::new();
                src.answer(
                    "playlist",
                    json!({"id": "PLx", "title": "test", "editable": true, "entries": []}),
                );
                src.answer(method, json!({"ok": true}));
                let b = Browse::new(src.clone(), PageCache::new(db.clone(), "none"));
                b.fetch::<PlaylistPage>(&PageRequest::Playlist(fetch_id.into()))
                    .await
                    .unwrap();
                assert!(
                    b.cached::<PlaylistPage>(&PageRequest::Playlist(mutation_id.into()))
                        .is_some()
                );
                if method == "playlist.add" {
                    b.playlist_add(mutation_id, &["aaaaaaaaaaa".into()], false)
                        .await
                        .unwrap();
                } else {
                    b.playlist_remove(mutation_id, &[("aaaaaaaaaaa".into(), "set-id".into())])
                        .await
                        .unwrap();
                }
                let expected = if method == "playlist.add" {
                    json!({"playlist_id": mutation_id, "video_ids": ["aaaaaaaaaaa"]})
                } else {
                    json!({"playlist_id": mutation_id, "entries": [{"video_id": "aaaaaaaaaaa", "set_video_id": "set-id"}]})
                };
                assert_eq!(src.calls.lock().unwrap()[1], (method, expected));
                assert!(db.cache_get("playlist:PLx", 2).unwrap().is_none());
            }
        }
    }

    struct GatedSource {
        source: Arc<FakeSource>,
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    impl BrowseSource for Arc<GatedSource> {
        async fn call(&self, method: &'static str, params: Value) -> Result<Value, BridgeError> {
            if method == "library" {
                self.started.notify_one();
                self.release.notified().await;
            }
            self.source.call(method, params).await
        }
    }

    #[tokio::test]
    async fn mutation_blocks_stale_writeback_but_failure_and_unrelated_keys_do_not() {
        check_stale_writeback(false).await;
    }

    #[tokio::test]
    async fn separate_connections_block_stale_writeback_but_failure_and_unrelated_keys_do_not() {
        check_stale_writeback(true).await;
    }

    async fn check_stale_writeback(separate_connections: bool) {
        for (method, succeeds, invalidates) in [
            ("like", true, true),
            ("unlike", true, true),
            ("like", false, false),
            ("playlist.add", true, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("cache.db");
            let db = Arc::new(if separate_connections {
                Db::open(&path).unwrap()
            } else {
                Db::open_in_memory().unwrap()
            });
            let _cache = PageCache::new(db.clone(), "none");
            db.cache_put("library:songs", "{\"items\":[]}", 1).unwrap();
            db.cache_put("home", "{\"shelves\":[]}", 1).unwrap();
            let fake = FakeSource::new();
            fake.answer("library", json!({"items": [], "cursor": "fresh-cursor"}));
            if succeeds {
                fake.answer(method, json!({"ok": true}));
            } else {
                fake.fail(method, ErrorKind::AuthExpired);
            }
            let src = Arc::new(GatedSource {
                source: fake,
                started: Default::default(),
                release: Default::default(),
            });
            let b = Arc::new(Browse::new(src.clone(), PageCache::new(db.clone(), "none")));
            let mutating = if separate_connections {
                Arc::new(Browse::new(
                    src.clone(),
                    PageCache::new(Arc::new(Db::open(&path).unwrap()), "none"),
                ))
            } else {
                b.clone()
            };
            let fetching = {
                let b = b.clone();
                tokio::spawn(async move {
                    b.fetch::<ItemList>(&PageRequest::Library(LibrarySection::Songs))
                        .await
                })
            };
            src.started.notified().await;
            let result = match method {
                "like" => mutating.like("aaaaaaaaaaa").await,
                "unlike" => mutating.unlike("aaaaaaaaaaa").await,
                _ => {
                    mutating
                        .playlist_add("PLx", &["aaaaaaaaaaa".into()], false)
                        .await
                }
            };
            let expected = if method == "playlist.add" {
                json!({"playlist_id": "PLx", "video_ids": ["aaaaaaaaaaa"]})
            } else {
                json!({"video_id": "aaaaaaaaaaa"})
            };
            assert_eq!(src.source.calls.lock().unwrap()[0], (method, expected));
            assert_eq!(result.is_ok(), succeeds);
            assert_eq!(
                db.cache_get("library:songs", 2).unwrap().is_none(),
                invalidates
            );
            src.release.notify_one();
            assert_eq!(
                fetching.await.unwrap().unwrap().cursor.as_deref(),
                Some("fresh-cursor")
            );
            assert_eq!(
                db.cache_get("library:songs", 3).unwrap().is_none(),
                invalidates
            );
            assert!(db.cache_get("home", 3).unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn shelf_calls_cache_and_uncached_calls_keep_their_wire_shapes() {
        let src = FakeSource::new();
        src.answer("shelf", json!({"items": [], "cursor": "fresh"}));
        src.answer("search", json!({"query": "q", "shelves": [], "items": []}));
        src.answer("search.suggestions", json!({"queries": [], "items": []}));
        src.answer("more", json!({"items": [], "cursor": "next"}));
        let db = Arc::new(Db::open_in_memory().unwrap());
        let b = Browse::new(src.clone(), PageCache::new(db.clone(), "none"));
        for params in [None, Some("p".into())] {
            let req = PageRequest::Shelf {
                id: "id".into(),
                params: params.clone(),
            };
            assert_eq!(
                req.cache_key(),
                format!("shelf:id:{}", params.as_deref().unwrap_or(""))
            );
            b.fetch::<ItemList>(&req).await.unwrap();
            assert_eq!(b.cached::<ItemList>(&req).unwrap().value.cursor, None);
            assert_eq!(
                req.params(),
                if params.is_some() {
                    json!({"id": "id", "params": "p"})
                } else {
                    json!({"id": "id"})
                }
            );
        }
        b.search("q").await.unwrap();
        b.search_filtered("q", SearchFilter::Songs).await.unwrap();
        b.suggestions("q").await.unwrap();
        b.more("cursor").await.unwrap();
        let calls = src.calls.lock().unwrap();
        assert_eq!(
            &calls[2..],
            &[
                ("search", json!({"query":"q"})),
                ("search", json!({"query":"q", "filter":"songs"})),
                ("search.suggestions", json!({"query":"q"})),
                ("more", json!({"cursor":"cursor"}))
            ]
        );
        for key in ["search", "search.suggestions", "more"] {
            assert!(db.cache_get(key, 2).unwrap().is_none());
        }
    }
}

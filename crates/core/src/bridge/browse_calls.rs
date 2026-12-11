use serde_json::{Value, json};

use super::{BridgeError, BridgeHandle, DEFAULT_TIMEOUT};
use crate::browse::*;

impl BridgeHandle {
    pub async fn shelf(&self, id: &str, params: Option<&str>) -> Result<ItemList, BridgeError> {
        let mut payload = json!({ "id": id });
        if let Some(params) = params {
            payload["params"] = json!(params);
        }
        self.call("shelf", payload, DEFAULT_TIMEOUT).await
    }
    pub async fn home(&self) -> Result<HomePage, BridgeError> {
        self.call("home", json!({}), DEFAULT_TIMEOUT).await
    }
    pub async fn search(&self, query: &str) -> Result<SearchPage, BridgeError> {
        self.call("search", json!({ "query": query }), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn search_filtered(
        &self,
        query: &str,
        filter: SearchFilter,
    ) -> Result<ItemList, BridgeError> {
        self.call(
            "search",
            json!({ "query": query, "filter": filter.as_str() }),
            DEFAULT_TIMEOUT,
        )
        .await
    }
    pub async fn suggestions(&self, query: &str) -> Result<Suggestions, BridgeError> {
        self.call(
            "search.suggestions",
            json!({ "query": query }),
            DEFAULT_TIMEOUT,
        )
        .await
    }
    pub async fn playlist(&self, id: &str) -> Result<PlaylistPage, BridgeError> {
        self.call("playlist", json!({ "id": id }), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn album(&self, id: &str) -> Result<AlbumPage, BridgeError> {
        self.call("album", json!({ "id": id }), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn artist(&self, id: &str) -> Result<ArtistPage, BridgeError> {
        self.call("artist", json!({ "id": id }), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn library(&self, section: LibrarySection) -> Result<ItemList, BridgeError> {
        self.call(
            "library",
            json!({ "section": section.as_str() }),
            DEFAULT_TIMEOUT,
        )
        .await
    }
    pub async fn history(&self) -> Result<HistoryPage, BridgeError> {
        self.call("library.history", json!({}), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn more(&self, cursor: &str) -> Result<MorePage, BridgeError> {
        self.call("more", json!({ "cursor": cursor }), DEFAULT_TIMEOUT)
            .await
    }
    pub async fn like_status(&self, video_id: &str) -> Result<Option<LikeStatus>, BridgeError> {
        self.call::<LikeStatusReply>(
            "track.like_status",
            json!({ "video_id": video_id }),
            DEFAULT_TIMEOUT,
        )
        .await
        .map(|r| r.status)
    }
    pub async fn like(&self, video_id: &str) -> Result<(), BridgeError> {
        self.call::<Value>("like", json!({ "video_id": video_id }), DEFAULT_TIMEOUT)
            .await
            .map(|_| ())
    }
    pub async fn unlike(&self, video_id: &str) -> Result<(), BridgeError> {
        self.call::<Value>("unlike", json!({ "video_id": video_id }), DEFAULT_TIMEOUT)
            .await
            .map(|_| ())
    }
    pub async fn playlist_create(
        &self,
        title: &str,
        video_ids: &[String],
    ) -> Result<String, BridgeError> {
        let v: Value = self
            .call(
                "playlist.create",
                json!({ "title": title, "video_ids": video_ids }),
                DEFAULT_TIMEOUT,
            )
            .await?;
        v.get("playlist_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| BridgeError::Protocol("playlist.create: missing playlist_id".into()))
    }
    pub async fn playlist_add(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        allow_duplicates: bool,
    ) -> Result<(), BridgeError> {
        let mut params = json!({ "playlist_id": playlist_id, "video_ids": video_ids });
        if allow_duplicates {
            params["allow_duplicates"] = json!(true);
        }
        self.call::<Value>("playlist.add", params, DEFAULT_TIMEOUT)
            .await
            .map(|_| ())
    }
    pub async fn playlist_remove(
        &self,
        playlist_id: &str,
        entries: &[(String, String)],
    ) -> Result<(), BridgeError> {
        let entries: Vec<Value> = entries
            .iter()
            .map(|(v, s)| json!({ "video_id": v, "set_video_id": s }))
            .collect();
        self.call::<Value>(
            "playlist.remove",
            json!({ "playlist_id": playlist_id, "entries": entries }),
            DEFAULT_TIMEOUT,
        )
        .await
        .map(|_| ())
    }
}

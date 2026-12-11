use ytm_core::models::{ResolvedStream, StreamSourceKind};

#[test]
fn stream_resolve_fixture_deserializes() {
    let s: ResolvedStream =
        serde_json::from_str(include_str!("../../../bridge/fixtures/stream.resolve.json")).unwrap();
    assert_eq!(s.itag, 774);
    assert_eq!(s.codec.as_deref(), Some("opus"));
    assert_eq!(s.expires_at, Some(1_791_234_567));
    assert_eq!(s.loudness_db, Some(4.5));
    assert_eq!(s.headers["Referer"], "https://music.youtube.com/");
    assert_eq!(s.source, StreamSourceKind::Bridge);
}

#[test]
fn resolved_stream_debug_is_redacted() {
    let s: ResolvedStream =
        serde_json::from_str(include_str!("../../../bridge/fixtures/stream.resolve.json")).unwrap();
    let dbg = format!("{s:?}");
    assert!(!dbg.contains("expire=1791234567"), "{dbg}");
    assert!(dbg.contains("itag=774"), "{dbg}");
}

#[test]
fn next_fixture_deserializes_into_up_next() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bridge/fixtures/next.json"),
    )
    .unwrap();
    let up: ytm_core::models::UpNext = serde_json::from_str(&text).unwrap();
    assert_eq!(up.playlist_id.as_deref(), Some("RDAMVMaaaaaaaaaaa"));
    assert_eq!(up.tracks.len(), 2);
    let seed = &up.tracks[0];
    assert_eq!(seed.video_id, "aaaaaaaaaaa");
    assert_eq!(seed.duration_s, Some(185));
    assert_eq!(seed.artist_line(), "Artist A");
    assert_eq!(
        seed.album.as_ref().unwrap().id.as_deref(),
        Some("MPREb_fakealbum")
    );
    assert_eq!(up.tracks[1].album, None);
    assert_eq!(up.tracks[1].artists[0].id, None);
}

#[test]
fn track_round_trip_and_artist_line() {
    use ytm_core::models::{ArtistRef, Track};
    let mut track: Track = serde_json::from_value(serde_json::json!({
        "video_id": "aaaaaaaaaaa", "title": "Synthetic track"
    }))
    .unwrap();
    assert_eq!(track.artist_line(), "");
    track.artists = vec![
        ArtistRef {
            name: "Artist A".into(),
            id: None,
        },
        ArtistRef {
            name: "Artist B".into(),
            id: None,
        },
    ];
    assert_eq!(track.artist_line(), "Artist A, Artist B");
    let encoded = serde_json::to_string(&track).unwrap();
    assert_eq!(serde_json::from_str::<Track>(&encoded).unwrap(), track);
}

fn expected(name: &str) -> serde_json::Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../bridge/fixtures/expected")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Deserializes, then checks that re-serializing loses nothing (catches fields Rust doesn't model).
fn round_trip<T: serde::de::DeserializeOwned + serde::Serialize>(name: &str) -> T {
    let value = expected(name);
    let typed: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        serde_json::to_value(&typed).unwrap(),
        value,
        "{name} round trip"
    );
    typed
}

#[test]
fn browse_fixtures_deserialize_into_rust_types() {
    use ytm_core::browse::*;
    let home: HomePage = round_trip("home");
    assert!(!home.shelves.is_empty());
    let _: SearchPage = round_trip("search");
    let _: Suggestions = round_trip("suggestions");
    let playlist: PlaylistPage = round_trip("playlist");
    assert!(!playlist.entries.is_empty());
    let _: PlaylistPage = round_trip("liked");
    let album: AlbumPage = round_trip("album");
    assert!(!album.tracks.is_empty());
    let _: ArtistPage = round_trip("artist");
    for name in [
        "library_playlists",
        "library_albums",
        "library_artists",
        "library_songs",
    ] {
        let _: ItemList = round_trip(name);
    }
    let _: HistoryPage = round_trip("history");
    let _: ytm_core::models::UpNext = round_trip("next");
}

#[test]
fn item_kinds_use_the_kind_tag() {
    use ytm_core::browse::Item;
    let song: Item = serde_json::from_value(serde_json::json!({
        "kind": "song", "video_id": "aaaaaaaaaaa", "title": "T", "artists": [], "album": null, "duration_s": null, "thumbnail": null
    })).unwrap();
    assert!(matches!(song, Item::Song(ref t) if t.video_id == "aaaaaaaaaaa"));
    let playlist: Item = serde_json::from_value(serde_json::json!({
        "kind": "playlist", "id": "PLx", "title": "P", "author": null, "item_count": null, "thumbnail": null
    })).unwrap();
    assert!(matches!(playlist, Item::Playlist(_)));
    assert!(serde_json::from_value::<Item>(serde_json::json!({ "kind": "podcast" })).is_err());
}

#[test]
fn cacheable_pages_strip_only_session_cursors() {
    use serde_json::json;
    use ytm_core::browse::*;
    let targets = json!([
        {"kind": "cursor", "cursor": "nested"},
        {"kind": "playlist", "id": "PLfake"},
        {"kind": "search", "filter": "songs"},
        {"kind": "browse", "id": "fake", "params": "fake-params"},
        {"kind": "browse", "id": "fake", "params": null},
        null
    ]);
    let shelves: Vec<serde_json::Value> = targets
        .as_array()
        .unwrap()
        .iter()
        .map(|more| json!({"title": "Synthetic", "items": [], "more": more}))
        .collect();
    fn check<T: Paged + serde::de::DeserializeOwned + serde::Serialize>(
        mut value: serde_json::Value,
    ) {
        let page: T = serde_json::from_value(value.clone()).unwrap();
        if value.get("cursor").is_some() {
            value["cursor"] = serde_json::Value::Null;
        }
        if let Some(shelves) = value.get_mut("shelves") {
            shelves[0]["more"] = serde_json::Value::Null;
        }
        assert_eq!(serde_json::to_value(page.without_cursor()).unwrap(), value);
    }
    check::<HomePage>(json!({"shelves": shelves, "cursor": "top"}));
    check::<HistoryPage>(json!({"shelves": shelves}));
    let mut album = expected("album");
    album["shelves"] = json!(shelves);
    check::<AlbumPage>(album);
    let mut artist = expected("artist");
    artist["shelves"] = json!(shelves);
    check::<ArtistPage>(artist);
    let mut items = expected("library_songs");
    items["cursor"] = json!("top");
    check::<ItemList>(items);
    let mut playlist = expected("playlist");
    playlist["cursor"] = json!("top");
    check::<PlaylistPage>(playlist);
}

#[test]
fn shelf_more_browse_round_trips() {
    use ytm_core::browse::ShelfMore;
    for params in [serde_json::Value::Null, serde_json::json!("fake-params")] {
        let value = serde_json::json!({"kind": "browse", "id": "fake", "params": params});
        let target: ShelfMore = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(target, ShelfMore::Browse { .. }));
        assert_eq!(serde_json::to_value(target).unwrap(), value);
    }
}

#[test]
fn more_page_accepts_each_continuation_shape() {
    use serde_json::json;
    use ytm_core::browse::MorePage;
    for (field, list) in [
        ("items", expected("library_songs")["items"].clone()),
        ("entries", expected("playlist")["entries"].clone()),
        ("shelves", expected("home")["shelves"].clone()),
    ] {
        let mut value = json!({"items": [], "entries": [], "shelves": [], "cursor": "next"});
        value[field] = list;
        let page: MorePage = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(page).unwrap(), value);
    }
    assert_eq!(
        serde_json::from_value::<MorePage>(json!({"cursor": null})).unwrap(),
        MorePage::default()
    );
}

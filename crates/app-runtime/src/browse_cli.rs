//! Browse diagnostics and library mutations, with cache output before startup.
use crate::cli;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{future::Future, io::Write, time::Instant};
use ytm_core::{
    browse::*,
    browse_service::{Browse, BrowseSource, PageRequest},
    models::ArtistRef,
    page_cache::PageCache,
    paths::AppPaths,
};

#[derive(Debug, PartialEq, Eq)]
pub enum BrowseCmd {
    Page {
        req: PageRequest,
        cached: bool,
        pages: u8,
    },
    Search {
        query: String,
        filter: Option<SearchFilter>,
    },
    Suggest {
        text: String,
    },
    Like(String),
    Unlike(String),
    PlaylistCreate {
        title: String,
        ids: Vec<String>,
    },
    PlaylistAdd {
        id: String,
        ids: Vec<String>,
        allow_duplicates: bool,
    },
    PlaylistRemove {
        id: String,
        video_id: String,
    },
}

pub fn parse_playlist_mutation(args: &[&str]) -> Result<BrowseCmd> {
    match args {
        ["playlist-create", title, ids @ ..] if !ids.is_empty() => Ok(BrowseCmd::PlaylistCreate {
            title: (*title).into(),
            ids: ids.iter().map(|id| (*id).into()).collect(),
        }),
        ["playlist-add", rest @ ..] => {
            let allow_duplicates = rest.first() == Some(&"--allow-duplicates");
            let rest = if allow_duplicates { &rest[1..] } else { rest };
            match rest {
                [id, ids @ ..]
                    if !ids.is_empty() && !rest.iter().any(|arg| arg.starts_with("--")) =>
                {
                    Ok(BrowseCmd::PlaylistAdd {
                        id: (*id).into(),
                        ids: ids.iter().map(|id| (*id).into()).collect(),
                        allow_duplicates,
                    })
                }
                _ => bail!("usage: playlist-add [--allow-duplicates] <playlist_id> <video_id>..."),
            }
        }
        _ => bail!("usage: playlist-create <title> <video_id>..."),
    }
}

pub fn parse_browse(args: &[&str]) -> Result<BrowseCmd> {
    fn value<'a>(arg: Option<&&'a str>, missing: &'static str) -> Result<&'a str> {
        arg.copied()
            .filter(|arg| !matches!(*arg, "--cached" | "--pages" | "--filter" | "--params"))
            .context(missing)
    }
    let (command, rest) = args.split_first().context("missing browse command")?;
    if matches!(*command, "search" | "suggest") {
        let mut words = Vec::new();
        let mut filter = None;
        let mut i = 0;
        while i < rest.len() {
            if rest[i] == "--filter" && *command == "search" && filter.is_none() {
                i += 1;
                filter = Some(match value(rest.get(i), "missing search filter")? {
                    "songs" => SearchFilter::Songs,
                    "videos" => SearchFilter::Videos,
                    "albums" => SearchFilter::Albums,
                    "artists" => SearchFilter::Artists,
                    "playlists" => SearchFilter::Playlists,
                    _ => bail!("invalid search filter"),
                });
            } else if rest[i].starts_with("--") {
                bail!("unexpected search option");
            } else {
                words.push(rest[i]);
            }
            i += 1;
        }
        let text = words.join(" ").trim().to_owned();
        if text.is_empty() {
            bail!("missing search text");
        }
        return Ok(if *command == "search" {
            BrowseCmd::Search {
                query: text,
                filter,
            }
        } else {
            BrowseCmd::Suggest { text }
        });
    }
    let (mut req, options) = match (*command, rest) {
        ("home", rest) => (PageRequest::Home, rest),
        ("history", rest) => (PageRequest::History, rest),
        ("liked", rest) => (PageRequest::Playlist("LM".into()), rest),
        ("library", [section, rest @ ..]) => (
            PageRequest::Library(match *section {
                "songs" => LibrarySection::Songs,
                "albums" => LibrarySection::Albums,
                "artists" => LibrarySection::Artists,
                "playlists" => LibrarySection::Playlists,
                _ => bail!("invalid library section"),
            }),
            rest,
        ),
        ("playlist" | "album" | "artist" | "shelf", [id, rest @ ..])
            if !id.is_empty() && !id.starts_with("--") =>
        {
            (
                match *command {
                    "playlist" => PageRequest::Playlist((*id).into()),
                    "album" => PageRequest::Album((*id).into()),
                    "artist" => PageRequest::Artist((*id).into()),
                    _ => PageRequest::Shelf {
                        id: (*id).into(),
                        params: None,
                    },
                },
                rest,
            )
        }
        _ => bail!("invalid browse command or missing argument"),
    };
    let mut cached = false;
    let mut pages = None;
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            "--cached" if !cached => cached = true,
            "--pages"
                if pages.is_none()
                    && matches!(req, PageRequest::Library(_) | PageRequest::Playlist(_)) =>
            {
                i += 1;
                let n: u8 = value(options.get(i), "missing page count")?
                    .parse()
                    .context("invalid page count")?;
                if !(1..=20).contains(&n) {
                    bail!("pages must be between 1 and 20");
                }
                pages = Some(n);
            }
            "--params" => {
                i += 1;
                let p = value(options.get(i), "missing shelf params")?;
                match &mut req {
                    PageRequest::Shelf { params, .. } if params.is_none() => {
                        *params = Some(p.into())
                    }
                    _ => bail!("params only applies once to shelf"),
                }
            }
            _ => bail!("unexpected browse option"),
        }
        i += 1;
    }
    Ok(BrowseCmd::Page {
        req,
        cached,
        pages: pages.unwrap_or(1),
    })
}

fn artists_text(artists: &[ArtistRef]) -> String {
    if artists.is_empty() {
        String::new()
    } else {
        format!(
            " — {}",
            artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}
pub fn item_line(item: &Item) -> String {
    let (kind, title, id, artists, extra) = match item {
        Item::Song(t) | Item::Video(t) => (
            if matches!(item, Item::Song(_)) {
                "song"
            } else {
                "video"
            },
            &t.title,
            &t.video_id,
            artists_text(&t.artists),
            t.duration_s.map(|s| format!("{}:{:02}", s / 60, s % 60)),
        ),
        Item::Album(a) => (
            "album",
            &a.title,
            &a.id,
            artists_text(&a.artists),
            a.year.clone(),
        ),
        Item::Playlist(p) => ("playlist", &p.title, &p.id, String::new(), None),
        Item::Artist(a) => ("artist", &a.name, &a.id, String::new(), None),
    };
    let extra = extra.map(|s| format!(" ({s})")).unwrap_or_default();
    format!("{kind:<8} {title}{artists}{extra} [{id}]")
}
pub fn shelf_lines(shelf: &Shelf) -> Vec<String> {
    let mut lines = vec![format!("## {}", shelf.title)];
    lines.extend(shelf.items.iter().map(|i| format!("  {}", item_line(i))));
    if let Some(more) = &shelf.more {
        lines.push(match more {
            ShelfMore::Playlist { id } => format!("  more: browse playlist {id}"),
            ShelfMore::Browse { id, params } => format!(
                "  more: browse shelf {id}{}",
                params
                    .as_ref()
                    .map(|p| format!(" --params {p:?}"))
                    .unwrap_or_default()
            ),
            ShelfMore::Search { filter } => {
                format!("  more: browse search <query> --filter {}", filter.as_str())
            }
            ShelfMore::Cursor { .. } => "  more: available in this session".into(),
        });
    }
    lines
}
pub fn age_text(fetched_at: i64, now: i64) -> String {
    let age = now.saturating_sub(fetched_at).max(0);
    match age {
        0 => "just now".into(),
        1..=59 => format!("{age} s"),
        60..=3599 => format!("{} min", age / 60),
        3600..=86399 => format!("{} h", age / 3600),
        _ => format!("{} d", age / 86400),
    }
}

// Decode concrete types on both paths, preserving invalid-cache eviction.
macro_rules! page_type {
    ($req:expr, $action:ident) => {
        match $req {
            PageRequest::Home => $action!(HomePage),
            PageRequest::Library(_) | PageRequest::Shelf { .. } => $action!(ItemList),
            PageRequest::History => $action!(HistoryPage),
            PageRequest::Playlist(_) => $action!(PlaylistPage),
            PageRequest::Album(_) => $action!(AlbumPage),
            PageRequest::Artist(_) => $action!(ArtistPage),
        }
    };
}
fn print_items(items: &[Item], out: &mut impl Write) -> Result<()> {
    for item in items {
        writeln!(out, "{}", item_line(item))?;
    }
    Ok(())
}
fn print_shelves(shelves: &[Shelf], out: &mut impl Write) -> Result<()> {
    for shelf in shelves {
        for line in shelf_lines(shelf) {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}
fn print_page(req: &PageRequest, value: Value, out: &mut impl Write) -> Result<()> {
    match req {
        PageRequest::Home => {
            print_shelves(&serde_json::from_value::<HomePage>(value)?.shelves, out)
        }
        PageRequest::History => {
            print_shelves(&serde_json::from_value::<HistoryPage>(value)?.shelves, out)
        }
        PageRequest::Library(_) | PageRequest::Shelf { .. } => {
            print_items(&serde_json::from_value::<ItemList>(value)?.items, out)
        }
        PageRequest::Playlist(_) => {
            let p: PlaylistPage = serde_json::from_value(value)?;
            writeln!(out, "playlist {} [{}]", p.title, p.id)?;
            for e in p.entries {
                writeln!(out, "{}", item_line(&Item::Song(e.track)))?;
            }
            Ok(())
        }
        PageRequest::Album(_) => {
            let p: AlbumPage = serde_json::from_value(value)?;
            writeln!(
                out,
                "album {}{} [{}]",
                p.title,
                artists_text(&p.artists),
                p.id
            )?;
            for t in p.tracks {
                writeln!(out, "{}", item_line(&Item::Song(t)))?;
            }
            print_shelves(&p.shelves, out)
        }
        PageRequest::Artist(_) => {
            let p: ArtistPage = serde_json::from_value(value)?;
            writeln!(out, "artist {} [{}]", p.name, p.id)?;
            print_shelves(&p.shelves, out)
        }
    }
}
pub async fn run(paths: &AppPaths, cmd: BrowseCmd) -> Result<()> {
    let saved = ytm_core::session::SessionStore::new(paths.session_file()).load_with_id()?;
    let owner = saved.map_or_else(|| "none".into(), |(id, _)| format!("session:{id}"));
    let cache = PageCache::new(cli::open_db(paths), &owner);
    run_with(cache, cmd, &mut std::io::stdout(), async {
        let services = cli::start_services(paths, cli::resources()?).await?;
        Ok((
            services.bridge.clone(),
            async move { services.finish().await },
        ))
    })
    .await
}
async fn run_with<S: BrowseSource, F: Future<Output = ()>>(
    cache: PageCache,
    cmd: BrowseCmd,
    out: &mut impl Write,
    start: impl Future<Output = Result<(S, F)>>,
) -> Result<()> {
    if let BrowseCmd::Page { req, cached, .. } = &cmd {
        let began = Instant::now();
        macro_rules! read {
            ($ty:ty) => {
                cache
                    .get::<$ty>(&req.cache_key())
                    .map(|c| (serde_json::to_value(c.value), c.fetched_at))
            };
        }
        let page = page_type!(req, read);
        let elapsed = began.elapsed();
        if let Some((value, fetched_at)) = page {
            print_page(req, value?, out)?;
            writeln!(
                out,
                "cache: {} ms (age {})",
                elapsed.as_millis(),
                age_text(fetched_at, ytm_core::now_unix())
            )?;
        } else {
            writeln!(out, "not cached")?;
        }
        out.flush()?;
        if *cached {
            return Ok(());
        }
    }
    let (source, finish) = start.await.context("could not start browse services")?;
    let browse = Browse::new(source, cache);
    let result = online(&browse, cmd, out).await;
    finish.await;
    result.context("browse operation failed")
}
async fn online<S: BrowseSource>(
    browse: &Browse<S>,
    cmd: BrowseCmd,
    out: &mut impl Write,
) -> Result<()> {
    match cmd {
        BrowseCmd::Page { req, pages, .. } => {
            let mut fetch_time = std::time::Duration::ZERO;
            macro_rules! fetch {
                ($ty:ty) => {{
                    let began = Instant::now();
                    let page = browse.fetch::<$ty>(&req).await?;
                    fetch_time += began.elapsed();
                    serde_json::to_value(page)?
                }};
            }
            let value = page_type!(&req, fetch);
            let mut cursor = value
                .get("cursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            print_page(&req, value, out)?;
            for _ in 1..pages {
                let Some(c) = cursor else {
                    break;
                };
                let began = Instant::now();
                let more = browse.more(&c).await?;
                fetch_time += began.elapsed();
                print_items(&more.items, out)?;
                for entry in more.entries {
                    writeln!(out, "{}", item_line(&Item::Song(entry.track)))?;
                }
                print_shelves(&more.shelves, out)?;
                cursor = more.cursor;
            }
            writeln!(out, "fetch: {} ms", fetch_time.as_millis())?;
        }
        BrowseCmd::Search { query, filter } => match filter {
            Some(filter) => print_items(&browse.search_filtered(&query, filter).await?.items, out)?,
            None => {
                let page = browse.search(&query).await?;
                writeln!(out, "search: {}", page.query)?;
                if let Some(corrected) = page.corrected_query {
                    writeln!(out, "corrected query: {corrected}")?;
                }
                print_shelves(&page.shelves, out)?;
            }
        },
        BrowseCmd::Suggest { text } => {
            let suggestions = browse.suggestions(&text).await?;
            for query in suggestions.queries {
                writeln!(out, "{query}")?;
            }
            print_items(&suggestions.items, out)?;
        }
        BrowseCmd::Like(id) => {
            browse.like(&id).await?;
            writeln!(out, "liked [{id}]")?;
        }
        BrowseCmd::Unlike(id) => {
            browse.unlike(&id).await?;
            writeln!(out, "unliked [{id}]")?;
        }
        BrowseCmd::PlaylistCreate { title, ids } => {
            if ids.is_empty() {
                bail!("playlist-create requires at least one video id");
            }
            let id = browse.playlist_create(&title, &ids).await?;
            writeln!(out, "created playlist [{id}]")?;
        }
        BrowseCmd::PlaylistAdd {
            id,
            ids,
            allow_duplicates,
        } => {
            if ids.is_empty() {
                bail!("playlist-add requires at least one video id");
            }
            browse.playlist_add(&id, &ids, allow_duplicates).await?;
            writeln!(out, "added to playlist [{id}]")?;
        }
        BrowseCmd::PlaylistRemove { id, video_id } => {
            remove_first(browse, &id, &video_id).await?;
            writeln!(out, "removed [{video_id}] from playlist [{id}]")?;
        }
    }
    out.flush()?;
    Ok(())
}
async fn remove_first<S: BrowseSource>(browse: &Browse<S>, id: &str, video_id: &str) -> Result<()> {
    let page = browse
        .fetch::<PlaylistPage>(&PageRequest::Playlist(id.into()))
        .await?;
    let mut entries = page.entries;
    let mut cursor = page.cursor;
    loop {
        if let Some(set_id) = entries.iter().find_map(|e| {
            (e.track.video_id == video_id)
                .then_some(e.set_video_id.as_ref())
                .flatten()
        }) {
            browse
                .playlist_remove(id, &[(video_id.into(), set_id.clone())])
                .await?;
            return Ok(());
        }
        let Some(c) = cursor else {
            bail!("not in this playlist");
        };
        let more = browse.more(&c).await?;
        entries = more.entries;
        cursor = more.cursor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::browse_service::PageRequest;
    use ytm_core::models::{ArtistRef, Track};

    #[test]
    fn parses_commands() {
        assert_eq!(
            parse_browse(&["home"]).unwrap(),
            BrowseCmd::Page {
                req: PageRequest::Home,
                cached: false,
                pages: 1
            }
        );
        assert_eq!(
            parse_browse(&["library", "songs", "--pages", "3"]).unwrap(),
            BrowseCmd::Page {
                req: PageRequest::Library(LibrarySection::Songs),
                cached: false,
                pages: 3
            }
        );
        assert_eq!(
            parse_browse(&["liked", "--cached"]).unwrap(),
            BrowseCmd::Page {
                req: PageRequest::Playlist("LM".into()),
                cached: true,
                pages: 1
            }
        );
        assert_eq!(
            parse_browse(&["search", "daft", "punk", "--filter", "albums"]).unwrap(),
            BrowseCmd::Search {
                query: "daft punk".into(),
                filter: Some(SearchFilter::Albums)
            }
        );
        assert_eq!(
            parse_browse(&["suggest", "daf"]).unwrap(),
            BrowseCmd::Suggest { text: "daf".into() }
        );
        for args in [
            vec!["library", "podcasts"],
            vec!["playlist"],
            vec!["home", "--pages", "99"],
            vec!["search"],
        ] {
            assert!(parse_browse(&args).is_err());
        }
    }
    #[test]
    fn item_lines() {
        let t = Track {
            video_id: "4D7u5KF7SP8".into(),
            title: "Get Lucky".into(),
            artists: vec![ArtistRef {
                name: "Daft Punk".into(),
                id: None,
            }],
            album: None,
            duration_s: Some(369),
            thumbnail: None,
        };
        assert_eq!(
            item_line(&Item::Song(t)),
            "song     Get Lucky — Daft Punk (6:09) [4D7u5KF7SP8]"
        );
        let a = AlbumSummary {
            id: "MPREb_x".into(),
            title: "Discovery".into(),
            artists: vec![ArtistRef {
                name: "Daft Punk".into(),
                id: None,
            }],
            year: Some("2001".into()),
            album_type: None,
            thumbnail: None,
        };
        assert_eq!(
            item_line(&Item::Album(a)),
            "album    Discovery — Daft Punk (2001) [MPREb_x]"
        );
    }
    #[test]
    fn ages() {
        assert_eq!(age_text(100, 100), "just now");
        assert_eq!(age_text(100, 220), "2 min");
        assert_eq!(age_text(0, 7200), "2 h");
        assert_eq!(age_text(0, 3 * 86400), "3 d");
        assert_eq!(age_text(220, 100), "just now");
    }

    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use ytm_core::{bridge::BridgeError, db::Db};

    #[derive(Clone, Default)]
    struct FakeSource {
        answers: Arc<Mutex<VecDeque<Value>>>,
        calls: Arc<Mutex<Vec<(&'static str, Value)>>>,
    }
    impl BrowseSource for FakeSource {
        async fn call(
            &self,
            method: &'static str,
            params: Value,
        ) -> std::result::Result<Value, BridgeError> {
            self.calls.lock().unwrap().push((method, params));
            Ok(self
                .answers
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected call"))
        }
    }
    fn cache() -> PageCache {
        PageCache::new(Arc::new(Db::open_in_memory().unwrap()), "none")
    }
    fn source(answers: Vec<Value>) -> FakeSource {
        FakeSource {
            answers: Arc::new(Mutex::new(answers.into())),
            ..Default::default()
        }
    }
    #[derive(Clone, Default)]
    struct Output {
        bytes: Arc<Mutex<Vec<u8>>>,
        flushed: Arc<Mutex<bool>>,
    }
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            *self.flushed.lock().unwrap() = true;
            Ok(())
        }
    }
    impl Output {
        fn text(&self) -> String {
            String::from_utf8(self.bytes.lock().unwrap().clone()).unwrap()
        }
    }

    #[tokio::test]
    async fn cached_content_is_flushed_before_failed_startup() {
        let cache = cache();
        cache.put(
            "home",
            &json!({"shelves": [{"title": "Cached home", "items": [], "more": null}]}),
        );
        let mut out = Output::default();
        let observed = out.clone();
        let start = async move {
            assert!(observed.text().contains("## Cached home"));
            assert!(observed.text().contains("cache:"));
            assert!(*observed.flushed.lock().unwrap());
            Err::<(FakeSource, std::future::Ready<()>), _>(anyhow::anyhow!("offline"))
        };
        let error = run_with(cache, parse_browse(&["home"]).unwrap(), &mut out, start)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("offline"));
    }

    #[tokio::test]
    async fn cached_only_never_starts_and_uses_each_concrete_type() {
        for (args, key, body, expected) in [
            (
                vec!["home"],
                "home",
                json!({"shelves": [{"title":"Home", "items":[]}]}),
                "## Home",
            ),
            (
                vec!["history"],
                "history",
                json!({"shelves": [{"title":"History", "items":[]}]}),
                "## History",
            ),
            (
                vec!["library", "songs"],
                "library:songs",
                json!({"items":[]}),
                "cache:",
            ),
            (
                vec!["shelf", "test"],
                "shelf:test:",
                json!({"items":[]}),
                "cache:",
            ),
            (
                vec!["liked"],
                "playlist:LM",
                json!({"id":"LM", "title":"Liked", "editable":false, "entries":[]}),
                "playlist Liked [LM]",
            ),
            (
                vec!["album", "MPREtest"],
                "album:MPREtest",
                json!({"id":"MPREtest", "title":"Album", "artists":[], "tracks":[], "shelves":[]}),
                "album Album [MPREtest]",
            ),
            (
                vec!["artist", "UCtest"],
                "artist:UCtest",
                json!({"id":"UCtest", "name":"Artist", "shelves":[]}),
                "artist Artist [UCtest]",
            ),
        ] {
            let db = Arc::new(Db::open_in_memory().unwrap());
            let cache = PageCache::new(db.clone(), "none");
            for (value, expected) in [(body, expected), (json!({"invalid": true}), "not cached")] {
                cache.put(key, &value);
                let mut args = args.clone();
                args.push("--cached");
                let mut out = Vec::new();
                run_with(
                    cache.clone(),
                    parse_browse(&args).unwrap(),
                    &mut out,
                    async {
                        panic!("cached-only started services");
                        #[allow(unreachable_code)]
                        Ok((FakeSource::default(), std::future::ready(())))
                    },
                )
                .await
                .unwrap();
                assert!(String::from_utf8(out).unwrap().contains(expected));
                if expected == "not cached" {
                    assert!(db.cache_get(key, 0).unwrap().is_none());
                }
            }
        }
    }

    #[tokio::test]
    async fn finishes_after_success_decode_failure_and_output_failure() {
        struct BrokenOutput;
        impl Write for BrokenOutput {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        for valid in [true, false] {
            let finished = Arc::new(Mutex::new(false));
            let flag = finished.clone();
            let src = source(vec![if valid {
                json!({"queries":["suggested"], "items":[]})
            } else {
                json!({})
            }]);
            let result = run_with(
                cache(),
                BrowseCmd::Suggest { text: "q".into() },
                &mut Vec::new(),
                async {
                    Ok((src, async move {
                        *flag.lock().unwrap() = true;
                    }))
                },
            )
            .await;
            assert_eq!(result.is_ok(), valid);
            assert!(*finished.lock().unwrap());
        }
        let finished = Arc::new(Mutex::new(false));
        let flag = finished.clone();
        assert!(
            run_with(
                cache(),
                BrowseCmd::Like("aaaaaaaaaaa".into()),
                &mut BrokenOutput,
                async {
                    Ok((source(vec![json!({"ok":true})]), async move {
                        *flag.lock().unwrap() = true;
                    }))
                }
            )
            .await
            .is_err()
        );
        assert!(*finished.lock().unwrap());
    }

    #[test]
    fn options_and_shelf_targets() {
        for option in ["--cached", "--pages", "--filter", "--params"] {
            for (args, expected) in [
                (
                    vec!["shelf", "id", "--params", option],
                    "missing shelf params",
                ),
                (vec!["liked", "--pages", option], "missing page count"),
                (
                    vec!["search", "q", "--filter", option],
                    "missing search filter",
                ),
            ] {
                assert_eq!(parse_browse(&args).unwrap_err().to_string(), expected);
            }
        }
        assert_eq!(
            parse_browse(&["shelf", "id", "--params", "a=b", "--cached"]).unwrap(),
            BrowseCmd::Page {
                req: PageRequest::Shelf {
                    id: "id".into(),
                    params: Some("a=b".into())
                },
                cached: true,
                pages: 1
            }
        );
        for args in [
            vec![],
            vec!["home", "extra"],
            vec!["playlist", "id", "--pages", "0"],
            vec!["playlist", "id", "--pages", "21"],
            vec!["playlist", "id", "--pages"],
            vec!["shelf", "id", "--params"],
            vec!["album", "id", "--params", "p"],
            vec!["search", " "],
            vec!["search", "x", "--filter", "bad"],
            vec!["suggest", "x", "--cached"],
        ] {
            assert!(parse_browse(&args).is_err(), "{args:?}");
        }
        assert!(parse_browse(&["playlist", "id", "--pages", "20"]).is_ok());
        for (more, expected) in [
            (
                ShelfMore::Playlist {
                    id: "PLtest".into(),
                },
                "browse playlist PLtest",
            ),
            (
                ShelfMore::Search {
                    filter: SearchFilter::Albums,
                },
                "browse search <query> --filter albums",
            ),
            (
                ShelfMore::Browse {
                    id: "test".into(),
                    params: Some("p".into()),
                },
                "browse shelf test --params \"p\"",
            ),
        ] {
            let lines = shelf_lines(&Shelf {
                title: "Shelf".into(),
                items: vec![],
                more: Some(more),
            });
            assert_eq!(lines[0], "## Shelf");
            assert!(lines[1].contains(expected));
        }
    }

    #[tokio::test]
    async fn fetch_time_excludes_output_on_every_page() {
        struct SlowOutput {
            bytes: Vec<u8>,
            delay: std::time::Duration,
        }
        impl Write for SlowOutput {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if bytes.contains(&b'\n') {
                    let began = Instant::now();
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    self.delay += began.elapsed();
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let src = source(vec![
            json!({"items":[{"kind":"artist", "id":"UCfirst", "name":"First"}], "cursor":"next"}),
            json!({"items":[{"kind":"artist", "id":"UCnext", "name":"Next"}]}),
        ]);
        let mut out = SlowOutput {
            bytes: Vec::new(),
            delay: Default::default(),
        };
        let began = Instant::now();
        online(
            &Browse::new(src.clone(), cache()),
            parse_browse(&["library", "songs", "--pages", "2"]).unwrap(),
            &mut out,
        )
        .await
        .unwrap();
        let elapsed = began.elapsed();
        let text = String::from_utf8(out.bytes).unwrap();
        let fetch_ms: u128 = text
            .lines()
            .find_map(|line| line.strip_prefix("fetch: "))
            .unwrap()
            .strip_suffix(" ms")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(src.calls.lock().unwrap().len(), 2);
        assert!(text.contains("First") && text.contains("Next"));
        assert!(fetch_ms <= (elapsed - out.delay).as_millis() + 10, "{text}");
    }

    #[tokio::test]
    async fn page_limit_and_cursor_exhaustion() {
        for (pages, cursor, count) in [(1, Some("next"), 1), (3, Some("next"), 2), (3, None, 1)] {
            let src = source(vec![
                json!({"items":[], "cursor":cursor}),
                json!({"items":[{"kind":"artist", "id":"UCtest", "name":"Next"}], "cursor":null}),
            ]);
            let mut out = Vec::new();
            online(
                &Browse::new(src.clone(), cache()),
                BrowseCmd::Page {
                    req: PageRequest::Library(LibrarySection::Songs),
                    cached: false,
                    pages,
                },
                &mut out,
            )
            .await
            .unwrap();
            let calls = src.calls.lock().unwrap();
            assert_eq!(calls.len(), count);
            if count == 2 {
                assert_eq!(calls[1], ("more", json!({"cursor":"next"})));
                assert!(String::from_utf8(out).unwrap().contains("Next"));
            }
        }
    }

    #[tokio::test]
    async fn remove_pages_to_first_removable_duplicate_and_reports_absence() {
        let entry = |set: Option<&str>| json!({"track":{"video_id":"aaaaaaaaaaa", "title":"Track", "artists":[]}, "set_video_id":set});
        for found in [true, false] {
            let src = source(vec![
                json!({"id":"PLtest", "title":"Test", "editable":true, "entries":[entry(None)], "cursor":"next"}),
                json!({"entries": if found { vec![entry(Some("first")), entry(Some("second"))] } else { vec![] }, "cursor":null}),
                json!({"ok":true}),
            ]);
            let result =
                remove_first(&Browse::new(src.clone(), cache()), "PLtest", "aaaaaaaaaaa").await;
            assert_eq!(result.is_ok(), found);
            let calls = src.calls.lock().unwrap();
            if found {
                assert_eq!(
                    calls[2],
                    (
                        "playlist.remove",
                        json!({"playlist_id":"PLtest", "entries":[{"video_id":"aaaaaaaaaaa", "set_video_id":"first"}]})
                    )
                );
            } else {
                assert_eq!(calls.len(), 2);
                assert_eq!(result.unwrap_err().to_string(), "not in this playlist");
            }
        }
    }

    #[tokio::test]
    async fn empty_playlist_create_is_rejected_before_source_call() {
        let src = source(vec![]);
        let result = online(
            &Browse::new(src.clone(), cache()),
            BrowseCmd::PlaylistCreate {
                title: "Title".into(),
                ids: vec![],
            },
            &mut Vec::new(),
        )
        .await;
        assert!(result.is_err());
        assert!(src.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn playlist_mutation_parsing_requires_tracks_and_supports_duplicate_flag() {
        assert_eq!(
            parse_playlist_mutation(&["playlist-create", "Title", "aaaaaaaaaaa"]).unwrap(),
            BrowseCmd::PlaylistCreate {
                title: "Title".into(),
                ids: vec!["aaaaaaaaaaa".into()]
            }
        );
        for allow_duplicates in [false, true] {
            let mut args = vec!["playlist-add"];
            if allow_duplicates {
                args.push("--allow-duplicates");
            }
            args.extend(["PLtest", "aaaaaaaaaaa", "aaaaaaaaaaa"]);
            assert_eq!(
                parse_playlist_mutation(&args).unwrap(),
                BrowseCmd::PlaylistAdd {
                    id: "PLtest".into(),
                    ids: vec!["aaaaaaaaaaa".into(), "aaaaaaaaaaa".into()],
                    allow_duplicates,
                }
            );
        }
        for args in [
            vec!["playlist-create"],
            vec!["playlist-create", "Title"],
            vec!["playlist-add"],
            vec!["playlist-add", "PLtest"],
            vec!["playlist-add", "--allow-duplicates"],
            vec!["playlist-add", "--allow-duplicates", "PLtest"],
            vec!["playlist-add", "--unknown", "PLtest", "aaaaaaaaaaa"],
            vec![
                "playlist-add",
                "--allow-duplicates",
                "--allow-duplicates",
                "PLtest",
                "aaaaaaaaaaa",
            ],
            vec![
                "playlist-add",
                "PLtest",
                "--allow-duplicates",
                "aaaaaaaaaaa",
            ],
        ] {
            assert!(parse_playlist_mutation(&args).is_err());
        }
    }

    #[tokio::test]
    async fn search_and_mutations_keep_arguments_and_print_results() {
        let cases = [
            (
                BrowseCmd::Search {
                    query: "a & b".into(),
                    filter: None,
                },
                "search",
                json!({"query":"a & b"}),
                json!({"query":"a & b", "shelves":[]}),
                "search: a & b",
            ),
            (
                BrowseCmd::Search {
                    query: "q".into(),
                    filter: Some(SearchFilter::Songs),
                },
                "search",
                json!({"query":"q", "filter":"songs"}),
                json!({"items":[]}),
                "",
            ),
            (
                BrowseCmd::Like("aaaaaaaaaaa".into()),
                "like",
                json!({"video_id":"aaaaaaaaaaa"}),
                json!({"ok":true}),
                "liked [aaaaaaaaaaa]",
            ),
            (
                BrowseCmd::Unlike("aaaaaaaaaaa".into()),
                "unlike",
                json!({"video_id":"aaaaaaaaaaa"}),
                json!({"ok":true}),
                "unliked [aaaaaaaaaaa]",
            ),
            (
                BrowseCmd::PlaylistCreate {
                    title: "Title".into(),
                    ids: vec!["aaaaaaaaaaa".into()],
                },
                "playlist.create",
                json!({"title":"Title", "video_ids":["aaaaaaaaaaa"]}),
                json!({"playlist_id":"PLnew"}),
                "created playlist [PLnew]",
            ),
            (
                BrowseCmd::PlaylistAdd {
                    id: "PLtest".into(),
                    ids: vec!["aaaaaaaaaaa".into()],
                    allow_duplicates: false,
                },
                "playlist.add",
                json!({"playlist_id":"PLtest", "video_ids":["aaaaaaaaaaa"]}),
                json!({"ok":true}),
                "added to playlist [PLtest]",
            ),
            (
                BrowseCmd::PlaylistAdd {
                    id: "PLtest".into(),
                    ids: vec!["aaaaaaaaaaa".into(), "aaaaaaaaaaa".into()],
                    allow_duplicates: true,
                },
                "playlist.add",
                json!({"playlist_id":"PLtest", "video_ids":["aaaaaaaaaaa", "aaaaaaaaaaa"], "allow_duplicates":true}),
                json!({"ok":true}),
                "added to playlist [PLtest]",
            ),
        ];
        for (cmd, method, params, response, expected) in cases {
            let src = source(vec![response]);
            let mut out = Vec::new();
            online(&Browse::new(src.clone(), cache()), cmd, &mut out)
                .await
                .unwrap();
            assert_eq!(*src.calls.lock().unwrap(), vec![(method, params)]);
            assert!(String::from_utf8(out).unwrap().contains(expected));
        }
    }
}

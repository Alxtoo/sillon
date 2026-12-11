use crate::{browse_cli, capture_cli, cli, login};

use anyhow::{Context, Result, bail};
use ytm_core::paths::AppPaths;
use ytm_core::session::{CookieJar, SessionStore};

const USAGE: &str = "usage: ytm-revamped-cli [--profile <absolute dir>] <library-index-summary | history-summary | history-identify | shuffle-sim [--mode random|balanced|discovery] [--signals none|synthetic] [--seed N] [--tracks N] [--artists N] [--dupes N] [--suggested N] [--show N] | login | import-cookies <file> | logout | resolve <id> [--via-ytdlp] | play <id>... [secs|pct%] | resume | browse <home|search|suggest|library|liked|history|playlist|album|artist|shelf> ... | like <video_id> | unlike <video_id> | playlist-create <title> <video_id>... | playlist-add [--allow-duplicates] <playlist_id> <video_id>... | playlist-remove <playlist_id> <video_id> | capture-fixtures <dir> --album <id> --artist <id> --playlist <id>>";

pub fn run() -> Result<()> {
    let options = ytm_app_runtime::profile::Options::parse(std::env::args_os().skip(1))?;
    let paths = options.paths()?;
    let args: Vec<String> = options
        .args
        .iter()
        .map(|arg| {
            arg.clone()
                .into_string()
                .map_err(|_| anyhow::anyhow!("command arguments must be Unicode"))
        })
        .collect::<Result<_>>()?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["shuffle-sim", rest @ ..] = args.as_slice() {
        return crate::shuffle_sim::run(rest);
    }

    if args.as_slice() == ["history-identify"] {
        return runtime()?.block_on(cli::history_identify(&paths));
    }
    if args.as_slice() == ["library-index-summary"] {
        println!(
            "{}",
            crate::library_index::cli_summary(&paths.history_file())?
        );
        return Ok(());
    }
    if args.as_slice() == ["history-summary"] {
        println!(
            "{}",
            crate::listening_history::cli_summary(&paths.history_file())?
        );
        return Ok(());
    }
    let _log_guard = ytm_core::logging::init(&paths.log_dir())?;
    match args.as_slice() {
        ["browse", rest @ ..] => {
            runtime()?.block_on(browse_cli::run(&paths, browse_cli::parse_browse(rest)?))
        }
        ["like", id] => runtime()?.block_on(browse_cli::run(
            &paths,
            browse_cli::BrowseCmd::Like((*id).into()),
        )),
        ["unlike", id] => runtime()?.block_on(browse_cli::run(
            &paths,
            browse_cli::BrowseCmd::Unlike((*id).into()),
        )),
        ["playlist-create" | "playlist-add", ..] => runtime()?.block_on(browse_cli::run(
            &paths,
            browse_cli::parse_playlist_mutation(&args)?,
        )),
        ["playlist-remove", id, video_id] => runtime()?.block_on(browse_cli::run(
            &paths,
            browse_cli::BrowseCmd::PlaylistRemove {
                id: (*id).into(),
                video_id: (*video_id).into(),
            },
        )),
        ["login"] => cmd_login(&paths),
        ["import-cookies", file] => cmd_import(&paths, file),
        ["logout"] => {
            SessionStore::new(paths.session_file()).clear()?;
            println!("Signed out.");
            Ok(())
        }
        ["resolve", id] => runtime()?.block_on(cli::resolve(&paths, id, false)),
        ["resolve", id, "--via-ytdlp"] => runtime()?.block_on(cli::resolve(&paths, id, true)),
        ["play", rest @ ..] if !rest.is_empty() => {
            let args = cli::parse_play_args(rest)?;
            runtime()?.block_on(cli::play(&paths, args))
        }
        [
            "capture-fixtures",
            dir,
            "--album",
            album,
            "--artist",
            artist,
            "--playlist",
            playlist,
        ] => runtime()?.block_on(capture_cli::run(
            &paths,
            std::path::Path::new(dir),
            album,
            artist,
            playlist,
        )),
        ["resume"] => runtime()?.block_on(cli::resume(&paths)),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn cmd_login(paths: &AppPaths) -> Result<()> {
    match login::run(&paths.login_profiles_dir())? {
        login::LoginOutcome::SignedIn(jar) => {
            SessionStore::new(paths.session_file()).save(&jar)?;
            tracing::info!(cookies = jar.cookies().len(), "signed in");
            println!("Signed in. Session saved.");
            Ok(())
        }
        login::LoginOutcome::Cancelled => bail!("sign-in was cancelled or timed out"),
    }
}

fn cmd_import(paths: &AppPaths, file: &str) -> Result<()> {
    let text = std::fs::read_to_string(file).context("could not read the cookies file")?;
    let now = ytm_core::now_unix();
    let jar = CookieJar::parse_netscape(&text, now)?;
    if !jar.is_signed_in(now) {
        bail!("the cookies file has no signed-in YouTube session (SAPISID missing)");
    }
    SessionStore::new(paths.session_file()).save(&jar)?;
    println!("Imported {} YouTube cookies.", jar.cookies().len());
    Ok(())
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_review_cli_import_invalidates_previous_account_pages() {
        use std::sync::Arc;
        use ytm_core::{db::Db, page_cache::PageCache};
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(root.path());
        let store = SessionStore::new(paths.session_file());
        let original = CookieJar::parse_netscape(
            "youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-account-a",
            ytm_core::now_unix(),
        )
        .unwrap();
        let old_id = store.save(&original).unwrap();
        let cache = PageCache::new(
            Arc::new(Db::open(&paths.database_file()).unwrap()),
            &format!("session:{old_id}"),
        );
        cache.put("home", &vec!["synthetic-account-a"]);
        let file = root.path().join("synthetic-cookies.txt");
        std::fs::write(
            &file,
            "youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-account-b",
        )
        .unwrap();
        cmd_import(&paths, file.to_str().unwrap()).unwrap();
        let (id, _) = SessionStore::new(paths.session_file())
            .load_with_id()
            .unwrap()
            .unwrap();
        let reopened = PageCache::new(
            Arc::new(Db::open(&paths.database_file()).unwrap()),
            &format!("session:{id}"),
        );
        assert!(
            reopened.get::<Vec<String>>("home").is_none(),
            "account B inherits account A's cached home"
        );
    }

    #[test]
    fn usage_names_the_cli_binary() {
        assert!(USAGE.starts_with("usage: ytm-revamped-cli [--profile <absolute dir>] <"));
    }

    #[test]
    fn import_saves_only_youtube_cookies_in_temporary_storage() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(root.path());
        let file = root.path().join("cookies.txt");
        std::fs::write(
            &file,
            "youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-sapisid\ngoogle.com\tTRUE\t/\tTRUE\t0\tSID\tfake-google",
        ).unwrap();
        cmd_import(&paths, file.to_str().unwrap()).unwrap();
        let jar = SessionStore::new(paths.session_file())
            .load()
            .unwrap()
            .unwrap();
        assert_eq!(jar.cookies().len(), 1);
        assert!(jar.is_signed_in(ytm_core::now_unix()));
        assert_eq!(jar.cookies()[0].domain, "youtube.com");
    }

    #[test]
    fn failed_import_preserves_existing_session() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(root.path());
        let original = CookieJar::parse_netscape(
            "youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-existing",
            ytm_core::now_unix(),
        )
        .unwrap();
        let store = SessionStore::new(paths.session_file());
        let id = store.save(&original).unwrap();
        let db = std::sync::Arc::new(ytm_core::db::Db::open(&paths.database_file()).unwrap());
        let owner = format!("session:{id}");
        let cache = ytm_core::page_cache::PageCache::new(db.clone(), &owner);
        cache.put("home", &vec![1u8]);
        let file = root.path().join("cookies.txt");
        assert!(cmd_import(&paths, file.to_str().unwrap()).is_err());
        for text in [
            "youtube.com\tTRUE\t/\tTRUE\t0\tYSC\tfake-anonymous",
            "youtube.com\tTRUE\t/\tTRUE\t1\tSAPISID\tfake-expired",
            "google.com\tTRUE\t/\tTRUE\t0\tSAPISID\tfake-foreign",
        ] {
            std::fs::write(&file, text).unwrap();
            assert!(cmd_import(&paths, file.to_str().unwrap()).is_err());
            assert_eq!(store.load().unwrap(), Some(original.clone()));
            let reopened = ytm_core::page_cache::PageCache::new(db.clone(), &owner);
            assert_eq!(reopened.get::<Vec<u8>>("home").unwrap().value, [1]);
        }
    }
}

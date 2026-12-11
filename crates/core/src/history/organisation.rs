//! Account-local, user-authored playlist organisation. Never removed by history deletion.
use super::{HistoryDb, HistoryError, library::valid_account};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

pub const MIGRATION: &str = "
CREATE TABLE playlist_folders (
 account TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, name_key TEXT NOT NULL,
 pinned INTEGER NOT NULL, position INTEGER NOT NULL, created_at INTEGER NOT NULL,
 updated_at INTEGER NOT NULL, PRIMARY KEY(account,id), UNIQUE(account,name_key)
);
CREATE TABLE playlist_folder_items (
 account TEXT NOT NULL, playlist_id TEXT NOT NULL, folder_id TEXT NOT NULL,
 title TEXT NOT NULL, thumbnail TEXT, last_seen_at INTEGER NOT NULL,
 PRIMARY KEY(account,playlist_id)
);
CREATE INDEX playlist_folder_members ON playlist_folder_items(account,folder_id);
CREATE TABLE playlist_tags (
 account TEXT NOT NULL, playlist_id TEXT NOT NULL, tag_key TEXT NOT NULL, tag TEXT NOT NULL,
 PRIMARY KEY(account,playlist_id,tag_key)
);
CREATE INDEX playlist_tag_names ON playlist_tags(account,tag_key);
CREATE TABLE playlist_tag_dictionary (
 account TEXT NOT NULL, tag_key TEXT NOT NULL, tag TEXT NOT NULL, PRIMARY KEY(account,tag_key)
);
CREATE TABLE playlist_saved_filters (
 account TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, text TEXT NOT NULL,
 tags TEXT NOT NULL, position INTEGER NOT NULL, PRIMARY KEY(account,id)
);";
pub const MAX_FOLDERS: usize = 100;
pub const MAX_ITEMS: usize = 2_000;
pub const MAX_TAGS: usize = 20;
pub const MAX_DISTINCT_TAGS: usize = 300;
pub const MAX_FILTERS: usize = 20;
pub const REFRESH_BATCH: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub pinned: bool,
    pub position: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub playlist_id: String,
    pub folder_id: String,
    pub title: String,
    pub thumbnail: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFilter {
    pub id: String,
    pub name: String,
    pub text: String,
    pub tags: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub folders: Vec<Folder>,
    pub members: Vec<Member>,
    pub tags: BTreeMap<String, Vec<String>>,
    pub filters: Vec<SavedFilter>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    Folder {
        id: Option<String>,
        name: String,
    },
    Pin {
        id: String,
        pinned: bool,
    },
    Reorder {
        id: String,
        down: bool,
    },
    DeleteFolder(String),
    Move {
        playlist_id: String,
        folder_id: Option<String>,
        title: String,
        thumbnail: Option<String>,
    },
    Tags {
        playlist_id: String,
        tags: Vec<String>,
    },
    Filter {
        id: Option<String>,
        name: String,
        text: String,
        tags: Vec<String>,
    },
    DeleteFilter(String),
    /// Caller splits metadata refreshes into bounded writer turns.
    Refresh(Vec<Member>),
}
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Validation(&'static str),
    #[error("Could not save playlist organisation. Please retry.")]
    Store(#[from] HistoryError),
}
impl From<rusqlite::Error> for Error {
    fn from(value: rusqlite::Error) -> Self {
        Self::Store(value.into())
    }
}
fn scope(account: &str) -> Result<(), Error> {
    if valid_account(account) {
        Ok(())
    } else {
        Err(Error::Validation("Sign in to organise playlists"))
    }
}
fn name(value: &str, max: usize) -> Result<String, Error> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(Error::Validation(
            "Enter a name within the displayed character limit.",
        ));
    }
    Ok(value.into())
}
fn playlist(value: &str) -> Result<(), Error> {
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        Err(Error::Validation("Invalid playlist identifier."))
    } else {
        Ok(())
    }
}
pub fn normalize_tags(tags: &[String]) -> Result<Vec<String>, Error> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Validation("Use at most 20 tags."));
    }
    let mut unique = BTreeMap::new();
    for tag in tags {
        let tag = name(tag, 30)?;
        unique.entry(tag.to_lowercase()).or_insert(tag);
    }
    Ok(unique.into_values().collect())
}
/// Canonical persisted artwork; applying this again must leave the value unchanged.
pub fn thumbnail(value: Option<&str>) -> Option<String> {
    value
        .filter(|s| s.len() <= 2048)
        .and_then(|s| crate::thumbnail::sized_url(s, 256, 256))
        .filter(|s| s.len() <= 2048)
}
fn exists(conn: &rusqlite::Connection, account: &str, id: &str) -> Result<(), Error> {
    if conn
        .query_row(
            "SELECT 1 FROM playlist_folders WHERE account=?1 AND id=?2",
            params![account, id],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        Ok(())
    } else {
        Err(Error::Validation("This folder no longer exists."))
    }
}
impl HistoryDb {
    /// Run on the shared read-only worker; all tables belong to one WAL snapshot.
    pub fn organisation_snapshot(&self, account: &str) -> Result<Snapshot, Error> {
        scope(account)?;
        let tx = self.conn.unchecked_transaction()?;
        let folders = tx.prepare("SELECT id,name,pinned,position FROM playlist_folders WHERE account=?1 ORDER BY pinned DESC,position,id LIMIT 100")?
            .query_map([account], |r| Ok(Folder { id:r.get(0)?,name:r.get(1)?,pinned:r.get(2)?,position:r.get(3)? }))?.collect::<Result<_,_>>()?;
        let members = tx.prepare("SELECT playlist_id,folder_id,title,thumbnail FROM playlist_folder_items WHERE account=?1 ORDER BY last_seen_at,playlist_id LIMIT 2000")?
            .query_map([account], |r| Ok(Member { playlist_id:r.get(0)?,folder_id:r.get(1)?,title:r.get(2)?,thumbnail:r.get(3)? }))?.collect::<Result<_,_>>()?;
        let mut tags = BTreeMap::<String, Vec<String>>::new();
        for row in tx.prepare("SELECT playlist_id,tag FROM playlist_tags WHERE account=?1 ORDER BY playlist_id,tag_key")?.query_map([account], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)))? {
            let (id, tag) = row?; tags.entry(id).or_default().push(tag);
        }
        let filters = tx.prepare("SELECT id,name,text,tags FROM playlist_saved_filters WHERE account=?1 ORDER BY position,id LIMIT 20")?
            .query_map([account], |r| {
                let tags: String = r.get(3)?;
                Ok(SavedFilter { id:r.get(0)?,name:r.get(1)?,text:r.get(2)?, tags:serde_json::from_str(&tags).map_err(|_| rusqlite::Error::InvalidQuery)? })
            })?.collect::<Result<_,_>>()?;
        Ok(Snapshot {
            folders,
            members,
            tags,
            filters,
        })
    }

    /// One transaction per user action; refresh batches are capped independently of UI callers.
    pub fn organisation_write(
        &mut self,
        account: &str,
        write: Write,
        now: i64,
    ) -> Result<String, Error> {
        scope(account)?;
        let tx = self.conn.transaction()?;
        let mut result = String::new();
        match write {
            Write::Folder { id, name: value } => {
                let value = name(&value, 60)?;
                let key = value.to_lowercase();
                let duplicate: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM playlist_folders WHERE account=?1 AND name_key=?2 AND id<>?3)", params![account,key,id.as_deref().unwrap_or("")], |r| r.get(0))?;
                if duplicate {
                    return Err(Error::Validation("A folder with this name already exists."));
                }
                result = if let Some(id) = id {
                    exists(&tx, account, &id)?;
                    tx.execute("UPDATE playlist_folders SET name=?3,name_key=?4,updated_at=?5 WHERE account=?1 AND id=?2", params![account,id,value,key,now])?;
                    id
                } else {
                    let count: u32 = tx.query_row(
                        "SELECT COUNT(*) FROM playlist_folders WHERE account=?1",
                        [account],
                        |r| r.get(0),
                    )?;
                    if count as usize >= MAX_FOLDERS {
                        return Err(Error::Validation("You can create up to 100 folders."));
                    }
                    let id: String =
                        tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
                    tx.execute("INSERT INTO playlist_folders SELECT ?1,?2,?3,?4,0,COALESCE(MAX(position),-1)+1,?5,?5 FROM playlist_folders WHERE account=?1", params![account,id,value,key,now])?;
                    id
                };
            }
            Write::Pin { id, pinned } => {
                exists(&tx, account, &id)?;
                tx.execute("UPDATE playlist_folders SET pinned=?3,updated_at=?4 WHERE account=?1 AND id=?2", params![account,id,pinned,now])?;
            }
            Write::Reorder { id, down } => {
                exists(&tx, account, &id)?;
                let ids = tx.prepare("SELECT id FROM playlist_folders WHERE account=?1 AND pinned=(SELECT pinned FROM playlist_folders WHERE account=?1 AND id=?2) ORDER BY position,id")?.query_map(params![account,id], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
                if let Some(index) = ids.iter().position(|v| v == &id) {
                    let other = if down {
                        index.checked_add(1)
                    } else {
                        index.checked_sub(1)
                    };
                    if let Some(other) = other.filter(|i| *i < ids.len()) {
                        let mut ids = ids;
                        ids.swap(index, other);
                        for (position, id) in ids.iter().enumerate() {
                            tx.execute("UPDATE playlist_folders SET position=?3,updated_at=?4 WHERE account=?1 AND id=?2", params![account,id,position as i64,now])?;
                        }
                    }
                }
            }
            Write::DeleteFolder(id) => {
                tx.execute(
                    "DELETE FROM playlist_folder_items WHERE account=?1 AND folder_id=?2",
                    params![account, id],
                )?;
                tx.execute(
                    "DELETE FROM playlist_folders WHERE account=?1 AND id=?2",
                    params![account, id],
                )?;
            }
            Write::Move {
                playlist_id,
                folder_id,
                title,
                thumbnail: art,
            } => {
                playlist(&playlist_id)?;
                if let Some(folder_id) = folder_id {
                    exists(&tx, account, &folder_id)?;
                    let count: u32 = tx.query_row("SELECT COUNT(*) FROM playlist_folder_items WHERE account=?1 AND playlist_id<>?2", params![account,playlist_id], |r| r.get(0))?;
                    if count as usize >= MAX_ITEMS {
                        return Err(Error::Validation(
                            "You can organise up to 2,000 playlists in folders.",
                        ));
                    }
                    let title: String = title.chars().take(512).collect();
                    tx.execute("INSERT INTO playlist_folder_items VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(account,playlist_id) DO UPDATE SET folder_id=excluded.folder_id,title=excluded.title,thumbnail=excluded.thumbnail,last_seen_at=excluded.last_seen_at", params![account,playlist_id,folder_id,title,thumbnail(art.as_deref()),now])?;
                } else {
                    tx.execute(
                        "DELETE FROM playlist_folder_items WHERE account=?1 AND playlist_id=?2",
                        params![account, playlist_id],
                    )?;
                }
            }
            Write::Tags { playlist_id, tags } => {
                playlist(&playlist_id)?;
                let tags = normalize_tags(&tags)?;
                // Keep the first display spelling across all playlists, including an edit of this one.
                let known = tx
                    .prepare("SELECT tag_key,tag FROM playlist_tag_dictionary WHERE account=?1")?
                    .query_map([account], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<Result<BTreeMap<_, _>, _>>()?;
                let previous = tx
                    .prepare(
                        "SELECT tag_key FROM playlist_tags WHERE account=?1 AND playlist_id=?2",
                    )?
                    .query_map(params![account, playlist_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                tx.execute(
                    "DELETE FROM playlist_tags WHERE account=?1 AND playlist_id=?2",
                    params![account, playlist_id],
                )?;
                for tag in tags {
                    let key = tag.to_lowercase();
                    let display = known.get(&key).unwrap_or(&tag);
                    tx.execute(
                        "INSERT OR IGNORE INTO playlist_tag_dictionary VALUES (?1,?2,?3)",
                        params![account, key, display],
                    )?;
                    tx.execute(
                        "INSERT INTO playlist_tags VALUES (?1,?2,?3,?4)",
                        params![account, playlist_id, key, display],
                    )?;
                }
                for key in previous {
                    tx.execute("DELETE FROM playlist_tag_dictionary WHERE account=?1 AND tag_key=?2 AND NOT EXISTS(SELECT 1 FROM playlist_tags WHERE account=?1 AND tag_key=?2)",params![account,key])?;
                }
                let count: u32 = tx.query_row(
                    "SELECT COUNT(*) FROM playlist_tag_dictionary WHERE account=?1",
                    [account],
                    |r| r.get(0),
                )?;
                if count as usize > MAX_DISTINCT_TAGS {
                    return Err(Error::Validation("Use at most 300 distinct tags."));
                }
            }
            Write::Filter {
                id,
                name: value,
                text,
                tags,
            } => {
                let value = name(&value, 40)?;
                if text.chars().count() > 200 {
                    return Err(Error::Validation(
                        "Filter text must be at most 200 characters.",
                    ));
                }
                let tags: Vec<_> = normalize_tags(&tags)?
                    .iter()
                    .map(|s| s.to_lowercase())
                    .collect();
                let tags =
                    serde_json::to_string(&tags).map_err(|_| Error::Validation("Invalid tags."))?;
                result = if let Some(id) = id {
                    if tx.execute("UPDATE playlist_saved_filters SET name=?3,text=?4,tags=?5 WHERE account=?1 AND id=?2", params![account,id,value,text,tags])? == 0 {
                        return Err(Error::Validation("This saved filter no longer exists."));
                    }
                    id
                } else {
                    let count: u32 = tx.query_row(
                        "SELECT COUNT(*) FROM playlist_saved_filters WHERE account=?1",
                        [account],
                        |r| r.get(0),
                    )?;
                    if count as usize >= MAX_FILTERS {
                        return Err(Error::Validation("You can save up to 20 filters."));
                    }
                    let id: String =
                        tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
                    tx.execute("INSERT INTO playlist_saved_filters SELECT ?1,?2,?3,?4,?5,COALESCE(MAX(position),-1)+1 FROM playlist_saved_filters WHERE account=?1", params![account,id,value,text,tags])?;
                    id
                };
            }
            Write::DeleteFilter(id) => {
                tx.execute(
                    "DELETE FROM playlist_saved_filters WHERE account=?1 AND id=?2",
                    params![account, id],
                )?;
            }
            Write::Refresh(members) => {
                if members.len() > REFRESH_BATCH {
                    return Err(Error::Validation("Metadata refresh batch is too large."));
                }
                for member in members {
                    let title: String = member.title.chars().take(512).collect();
                    tx.execute("UPDATE playlist_folder_items SET title=?3,thumbnail=?4,last_seen_at=?5 WHERE account=?1 AND playlist_id=?2", params![account,member.playlist_id,title,thumbnail(member.thumbnail.as_deref()),now])?;
                }
            }
        }
        tx.commit()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;

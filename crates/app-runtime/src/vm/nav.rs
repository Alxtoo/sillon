//! Routes and back/forward history.

use ytm_core::browse::{LibrarySection, SearchFilter};
use ytm_core::browse_service::PageRequest;

pub const MAX_HISTORY: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LibraryTab {
    Playlists,
    Liked,
    Songs,
    Albums,
    Artists,
    History,
    Smart,
}

impl LibraryTab {
    pub const ALL: [LibraryTab; 7] = [
        Self::Playlists,
        Self::Liked,
        Self::Songs,
        Self::Albums,
        Self::Artists,
        Self::History,
        Self::Smart,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Playlists => "Playlists",
            Self::Liked => "Liked songs",
            Self::Songs => "Songs",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
            Self::History => "History",
            Self::Smart => "Smart playlists",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Search {
        query: String,
        filter: Option<SearchFilter>,
    },
    Library(LibraryTab),
    Playlist(String),
    PlaylistFolder(String),
    Album(String),
    Artist(String),
    Shelf {
        id: String,
        params: Option<String>,
        title: String,
    },
    /// A session-bound "see all" list. Never cached; it can expire after a restart.
    More {
        cursor: String,
        title: String,
        origin: Box<Route>,
    },
    SmartPlaylist(String),
    SmartPlaylistEdit(Option<String>),
    PlaylistHistory(String),
    PlaylistSnapshot {
        playlist_id: String,
        snapshot_id: i64,
    },
    Stats,
    SmartDj,
    Settings,
}

impl Route {
    /// The cacheable page behind this route, if any.
    pub fn request(&self) -> Option<PageRequest> {
        Some(match self {
            Self::Home => PageRequest::Home,
            Self::Library(LibraryTab::Playlists) => PageRequest::Library(LibrarySection::Playlists),
            Self::Library(LibraryTab::Liked) => PageRequest::Playlist("LM".into()),
            Self::Library(LibraryTab::Songs) => PageRequest::Library(LibrarySection::Songs),
            Self::Library(LibraryTab::Albums) => PageRequest::Library(LibrarySection::Albums),
            Self::Library(LibraryTab::Artists) => PageRequest::Library(LibrarySection::Artists),
            Self::Library(LibraryTab::History) => PageRequest::History,
            Self::Playlist(id) => PageRequest::Playlist(id.clone()),
            Self::Album(id) => PageRequest::Album(id.clone()),
            Self::Artist(id) => PageRequest::Artist(id.clone()),
            Self::Shelf { id, params, .. } => PageRequest::Shelf {
                id: id.clone(),
                params: params.clone(),
            },
            Self::Search { .. }
            | Self::More { .. }
            | Self::Settings
            | Self::PlaylistHistory(_)
            | Self::PlaylistSnapshot { .. }
            | Self::SmartDj
            | Self::Stats
            | Self::PlaylistFolder(_)
            | Self::Library(LibraryTab::Smart)
            | Self::SmartPlaylist(_)
            | Self::SmartPlaylistEdit(_) => return None,
        })
    }

    /// Which sidebar entry is highlighted.
    pub fn nav_key(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Library(_)
            | Self::PlaylistFolder(_)
            | Self::SmartPlaylist(_)
            | Self::SmartPlaylistEdit(_)
            | Self::PlaylistHistory(_)
            | Self::PlaylistSnapshot { .. } => "library",
            Self::Settings => "settings",
            Self::Stats => "stats",
            Self::SmartDj => "dj",
            _ => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Navigator {
    back: Vec<Route>,
    current: Route,
    forward: Vec<Route>,
}

impl Default for Navigator {
    fn default() -> Self {
        Self::new()
    }
}

impl Navigator {
    pub fn new() -> Self {
        Self {
            back: Vec::new(),
            current: Route::Home,
            forward: Vec::new(),
        }
    }

    pub fn current(&self) -> &Route {
        &self.current
    }

    /// Opens `route`. Returns false when it is already current (the caller reloads instead).
    pub fn go(&mut self, route: Route) -> bool {
        if route == self.current {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.current, route));
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        self.forward.clear();
        true
    }

    /// Replaces the current route without a history entry (tabs and filters).
    pub fn replace(&mut self, route: Route) {
        self.current = route;
    }

    pub fn back(&mut self) -> bool {
        let Some(previous) = self.back.pop() else {
            return false;
        };
        self.forward
            .push(std::mem::replace(&mut self.current, previous));
        true
    }

    pub fn forward(&mut self) -> bool {
        let Some(next) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.current, next));
        true
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_back_forward_and_reload() {
        let mut n = Navigator::new();
        assert_eq!(n.current(), &Route::Home);
        assert!(!n.go(Route::Home), "same route is a reload, not history");
        assert!(n.go(Route::Album("MPREa".into())));
        assert!(n.go(Route::Artist("UCa".into())));
        assert!(n.back());
        assert_eq!(n.current(), &Route::Album("MPREa".into()));
        assert!(n.can_forward());
        assert!(n.go(Route::Library(LibraryTab::Liked)));
        assert!(!n.can_forward(), "a new route clears forward history");
        assert!(n.back() && n.back());
        assert_eq!(n.current(), &Route::Home);
        assert!(!n.back());
        n.replace(Route::Library(LibraryTab::Albums));
        assert!(!n.can_back());
    }

    #[test]
    fn history_is_capped() {
        let mut n = Navigator::new();
        for i in 0..(MAX_HISTORY + 10) {
            n.go(Route::Album(format!("MPRE{i}")));
        }
        let mut steps = 0;
        while n.back() {
            steps += 1;
        }
        assert_eq!(steps, MAX_HISTORY);
    }

    #[test]
    fn requests_and_nav_keys() {
        use ytm_core::browse::LibrarySection;
        use ytm_core::browse_service::PageRequest;
        assert_eq!(
            Route::Library(LibraryTab::Liked).request(),
            Some(PageRequest::Playlist("LM".into()))
        );
        assert_eq!(
            Route::Library(LibraryTab::Songs).request(),
            Some(PageRequest::Library(LibrarySection::Songs))
        );
        assert_eq!(
            Route::Library(LibraryTab::History).request(),
            Some(PageRequest::History)
        );
        assert_eq!(
            Route::Search {
                query: "x".into(),
                filter: None
            }
            .request(),
            None
        );
        assert_eq!(
            Route::More {
                cursor: "c".into(),
                title: "t".into(),
                origin: Box::new(Route::Home)
            }
            .request(),
            None
        );
        assert_eq!(Route::Settings.nav_key(), "settings");
        assert_eq!(Route::Playlist("PL".into()).nav_key(), "");
        // There is no Search rail item; results highlight nothing.
        assert_eq!(
            Route::Search {
                query: "x".into(),
                filter: None
            }
            .nav_key(),
            ""
        );
        assert_eq!(
            LibraryTab::from_index(LibraryTab::Albums.index()),
            Some(LibraryTab::Albums)
        );
    }
}

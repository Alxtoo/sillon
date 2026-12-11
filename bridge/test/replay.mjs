import { readFile } from 'node:fs/promises';
import { YTMusic, Parser, YTNodes, Log } from 'youtubei.js';
import { homeFromFeed, searchPageFromResult, suggestionsFromSections, playlistPageFromPlaylist,
  albumPageFromAlbum, artistPageFromArtist, itemListFromLibrary, historyFromShelves } from '../src/browse.mjs';
import { tracksFromPanel } from '../src/tracks.mjs';

// Sanitized replay omits menu mutations and includes an unsupported navigation icon.
Log.setLevel(Log.Level.NONE);

const offline = { execute: async () => { throw new Error('offline replay'); }, session: { logged_in: true } };
const response = data => ({ success: true, status_code: 200, data });
const cursor = (_kind, source) => source?.has_continuation ? 'c0ffee0000000000' : null;
export const FIXTURE_IDS = { playlist: 'PLfixture', album: 'MPREb_fixture', artist: 'UCfixturefixturefixture1' };
const library = raw => itemListFromLibrary(new YTMusic.Library(response(raw), offline), cursor);
export const REPLAYS = {
  home: raw => homeFromFeed(new YTMusic.HomeFeed(response(raw), offline), cursor),
  search: raw => searchPageFromResult(new YTMusic.Search(response(raw), offline), 'daft punk'),
  suggestions: raw => suggestionsFromSections(Parser.parseResponse(raw).contents_memo?.getType(YTNodes.SearchSuggestionsSection) ?? []),
  playlist: raw => playlistPageFromPlaylist(new YTMusic.Playlist(response(raw), offline), FIXTURE_IDS.playlist, cursor),
  liked: raw => playlistPageFromPlaylist(new YTMusic.Playlist(response(raw), offline), 'LM', cursor),
  album: raw => albumPageFromAlbum(new YTMusic.Album(response(raw)), FIXTURE_IDS.album),
  artist: raw => artistPageFromArtist(new YTMusic.Artist(response(raw), offline), FIXTURE_IDS.artist),
  library_playlists: library,
  library_albums: library,
  library_artists: library,
  library_songs: library,
  history: raw => historyFromShelves(Parser.parseResponse(raw).contents_memo?.getType(YTNodes.MusicShelf) ?? []),
  next: raw => tracksFromPanel(Parser.parseResponse(raw).contents_memo?.getType(YTNodes.PlaylistPanel)?.[0]),
};
export async function readRaw(name) {
  return JSON.parse(await readFile(new URL(`../fixtures/raw/${name}.json`, import.meta.url), 'utf8'));
}

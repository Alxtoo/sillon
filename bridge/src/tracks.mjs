import { largestThumbnail } from './text.mjs';

const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;

export function toTrack(v) {
  const artists = (v.artists ?? []).filter(a => a?.name).map(a => ({ name: a.name, id: a.channel_id ?? null }));
  const seconds = v.duration?.seconds;
  return {
    video_id: v.video_id,
    title: v.title?.toString() ?? '',
    artists: artists.length > 0 ? artists : (v.author ? [{ name: String(v.author), id: null }] : []),
    album: v.album?.name ? { name: v.album.name, id: v.album.id ?? null } : null,
    duration_s: Number.isFinite(seconds) && seconds > 0 ? Math.round(seconds) : null,
    thumbnail: largestThumbnail(v.thumbnail),
  };
}

/** PlaylistPanel (youtubei.js getUpNext) -> { tracks, playlist_id }, deduplicated by video id. */
export function tracksFromPanel(panel) {
  const seen = new Set();
  const tracks = [];
  for (const item of panel?.contents ?? []) {
    const v = item?.primary ?? item;
    if (!VIDEO_ID.test(v?.video_id ?? '') || seen.has(v.video_id)) continue;
    seen.add(v.video_id);
    tracks.push(toTrack(v));
  }
  return { tracks, playlist_id: panel?.playlist_id ?? null };
}

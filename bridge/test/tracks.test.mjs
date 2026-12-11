import { test } from 'node:test';
import assert from 'node:assert/strict';
import { toTrack, tracksFromPanel } from '../src/tracks.mjs';

const video = (id, extra = {}) => ({
  video_id: id,
  title: { toString: () => `Title ${id}` },
  artists: [{ name: 'Artist A', channel_id: 'UCaaaaaaaaaaaaaaaaaaaaaa' }, { name: 'Artist B' }],
  album: { id: 'MPREb_fakealbum', name: 'Album' },
  duration: { text: '3:05', seconds: 185 },
  thumbnail: [{ url: 'https://lh3.googleusercontent.com/fake=w60-h60', width: 60, height: 60 },
              { url: 'https://lh3.googleusercontent.com/fake=w544-h544', width: 544, height: 544 }],
  author: 'Artist A',
  ...extra,
});

test('maps a panel video to the Track shape', () => {
  assert.deepEqual(toTrack(video('aaaaaaaaaaa')), {
    video_id: 'aaaaaaaaaaa',
    title: 'Title aaaaaaaaaaa',
    artists: [{ name: 'Artist A', id: 'UCaaaaaaaaaaaaaaaaaaaaaa' }, { name: 'Artist B', id: null }],
    album: { name: 'Album', id: 'MPREb_fakealbum' },
    duration_s: 185,
    thumbnail: 'https://lh3.googleusercontent.com/fake=w544-h544',
  });
});

test('falls back to the author line when there are no artist runs', () => {
  const t = toTrack(video('bbbbbbbbbbb', { artists: undefined, album: undefined, duration: { seconds: NaN } }));
  assert.deepEqual(t.artists, [{ name: 'Artist A', id: null }]);
  assert.equal(t.album, null);
  assert.equal(t.duration_s, null);
});

test('unwraps PlaylistPanelVideoWrapper items and skips non-videos', () => {
  const panel = {
    playlist_id: 'RDAMVMaaaaaaaaaaa',
    contents: [
      video('aaaaaaaaaaa'),
      { primary: video('bbbbbbbbbbb'), counterpart: [] },
      { type: 'AutomixPreviewVideo' },
      video('aaaaaaaaaaa'),
    ],
  };
  const out = tracksFromPanel(panel);
  assert.deepEqual(out.tracks.map(t => t.video_id), ['aaaaaaaaaaa', 'bbbbbbbbbbb']);
  assert.equal(out.playlist_id, 'RDAMVMaaaaaaaaaaa');
});

test('empty panels and invalid ids produce no tracks', () => {
  assert.deepEqual(tracksFromPanel(null), { tracks: [], playlist_id: null });
  assert.deepEqual(tracksFromPanel({ contents: [null, video('bad'), {}] }), { tracks: [], playlist_id: null });
});

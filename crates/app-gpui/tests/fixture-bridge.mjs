// Packaged acceptance fixture only: never replaces the normal companion in a release.
import assert from 'node:assert/strict';
import { createInterface } from 'node:readline';
import { createServer } from 'node:http';
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';
const pcm = Buffer.alloc(44 + 8000 * 2 * 60);
pcm.write('RIFF'); pcm.writeUInt32LE(pcm.length - 8, 4); pcm.write('WAVEfmt ', 8);
pcm.writeUInt32LE(16, 16); pcm.writeUInt16LE(1, 20); pcm.writeUInt16LE(1, 22);
pcm.writeUInt32LE(8000, 24); pcm.writeUInt32LE(16000, 28);
pcm.writeUInt16LE(2, 32); pcm.writeUInt16LE(16, 34); pcm.write('data', 36);
pcm.writeUInt32LE(pcm.length - 44, 40);
// mpv must be able to seek before paused restoration; the old fixture ignored Range.
function byteRange(value, length) {
  const match = /^bytes=(\d+)-(\d*)$/.exec(value ?? '');
  if (!match) return null;
  const start = Number(match[1]);
  const end = match[2] ? Math.min(Number(match[2]), length - 1) : length - 1;
  return Number.isSafeInteger(start) && start <= end && start < length ? [start, end] : null;
}
assert.deepEqual(byteRange('bytes=12-', 60), [12, 59]);
assert.deepEqual(byteRange('bytes=12-19', 60), [12, 19]);
assert.deepEqual(byteRange('bytes=0-99', 60), [0, 59]);
for (const invalid of ['bytes=60-', 'bytes=20-12', 'bad']) assert.equal(byteRange(invalid, 60), null);
const server = createServer((request, response) => {
  const range = byteRange(request.headers.range, pcm.length);
  if (process.env.P112_PROFILE) appendFileSync(join(process.env.P112_PROFILE, 'fixture-http.jsonl'), JSON.stringify({range: request.headers.range ?? null, served: range}) + '\n');
  if (request.headers.range && !range) {
    response.writeHead(416, {'Content-Range': `bytes */${pcm.length}`});
    response.end(); return;
  }
  const [start, end] = range ?? [0, pcm.length - 1];
  response.writeHead(range ? 206 : 200, { 'Content-Type': 'audio/wav', 'Accept-Ranges': 'bytes',
    'Content-Length': end - start + 1, ...(range ? {'Content-Range': `bytes ${start}-${end}/${pcm.length}`} : {}) });
  response.end(pcm.subarray(start, end + 1));
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
// Distinct per-row artwork for loading measurements; the harness seeds the matching disk cache.
const art = Number(process.env.YTM_FIXTURE_ART ?? 0);
const track = i => ({ video_id: `p11${String(i).padStart(8, '0')}`, title: `Fixture track ${i}`,
  artists: [{ name: 'Synthetic silence', id: null }], album: { name: 'Fixture album', id: 'fixture-album' }, duration_s: 60,
  thumbnail: art ? `https://i.ytimg.com/vi/p118art${i % art}/default.jpg` : 'https://i.ytimg.com/vi/p112fixture/default.jpg' });
const shelves = [{ title: 'Synthetic 1500 tracks', items: Array.from({ length: 1500 }, (_, i) => ({ kind: 'song', ...track(i) })), more: null }];
const thumb = 'https://i.ytimg.com/vi/p112fixture/default.jpg';
const playlist = { kind: 'playlist', id: 'PLfixture', title: 'Fixture playlist', author: 'Synthetic silence', item_count: '1500 tracks', thumbnail: thumb };
const artist = { kind: 'artist', id: 'UCfixture', name: 'Fixture artist', subscribers: 'Offline fixture', thumbnail: thumb };
const album = { kind: 'album', id: 'album0', title: 'After hours', artists: [{ name: 'Fixture collection', id: null }], thumbnail: thumb };
const entries = (start, count) => Array.from({length:count}, (_,i)=>({track:track(start+i),set_video_id:`entry-${start+i}`}));
const cancellation = process.env.YTM_FIXTURE_CANCEL === '1';
let playlistCalls = 0;
const nowLike = process.env.YTM_FIXTURE_NOW_LIKE === '1';
const likes = new Set(nowLike ? ['p1100000000'] : []);
const removed = new Set();
const input = createInterface({ input: process.stdin });
input.on('line', async line => {
  const { id, method, params = {} } = JSON.parse(line);
  if (process.env.P112_PROFILE) appendFileSync(join(process.env.P112_PROFILE, 'fixture-requests.jsonl'), JSON.stringify({method, params: {query: params.query, video_id: params.video_id}}) + '\n');
  let result = {};
  if (method === 'hello') result = { protocol: 1, youtubei: 'synthetic acceptance fixture' };
  else if (method === 'account.id' && process.env.YTM_FIXTURE_HISTORY === '1') result = {source:'datasync',outcome:'resolved',account_id:'p115Synthetic||'};
  else if (method === 'session.set') result = { signed_in: true, session_generation: params.session_generation };
  else if (method === 'session.clear') result = { signed_in: false, session_generation: params.session_generation };
  // P11.7c: the health banner states, offline (Retry) and session expired (Sign in).
  else if (method === 'home' && ['offline', 'expired'].includes(process.env.YTM_FIXTURE_BANNER)) {
    const expired = process.env.YTM_FIXTURE_BANNER === 'expired';
    process.stdout.write(JSON.stringify({id,ok:false,error:{kind:expired ? 'auth_expired' : 'network',message:'Synthetic banner state',retryable:!expired}})+'\n'); return;
  }
  else if (method === 'home') result = { shelves: [
    { title: 'On your turntable', items: Array.from({ length: 6 }, (_, i) => ({ kind: 'album', id: `album${i}`, title: ['After hours', 'Soft signal', 'Blue room', 'Night drive', 'First light', 'Still life'][i], artists: [{ name: 'Fixture collection', id: null }], thumbnail: `https://i.ytimg.com/vi/p113album${i}/default.jpg` })), more: null },
    ...shelves, {title:'Your collection',items:[playlist,artist],more:{kind:'playlist',id:'PLfixture'}}], cursor: null };
  else if (method === 'search.suggestions') result = { queries: [params.query, `${params.query} live`], items: [{kind:'song',...track(0)},playlist] };
  else if (method === 'like' || method === 'unlike') {
    await new Promise(resolve=>setTimeout(resolve,250));
    if (process.env.YTM_FIXTURE_MUTATION_FAIL === '1') { process.stdout.write(JSON.stringify({id,ok:false,error:{kind:'network',message:'Synthetic mutation failure',retryable:true}})+'\n'); return; }
    if (method === 'like') likes.add(params.video_id); else likes.delete(params.video_id);
    result = {ok:true};
  }
  else if (method === 'playlist.add') result = {ok:true};
  else if (method === 'playlist.remove') { for (const entry of params.entries) removed.add(entry.set_video_id); result={ok:true}; }
  else if (method === 'playlist.create') result = {ok:true,playlist_id:'PLcreated'};
  else if (method === 'search') {
    if (params.query === 'slow') await new Promise(resolve => setTimeout(resolve, 4000));
    if (params.query === 'fail') {
      process.stdout.write(JSON.stringify({ id, ok: false, error: { kind: 'network', message: 'Synthetic failed request', retryable: true } }) + '\n'); return;
    }
    result = { query: params.query, corrected_query: null, shelves: [{ ...shelves[0], title: params.query, ...(params.query === 'oversize' ? { items: shelves[0].items.map(t => ({ ...t, title: 'SYNTHETIC OVERSIZE ' + 'x'.repeat(2000), thumbnail: null })) } : {}) }], cursor: null };
  } else if (method === 'stream.resolve') result = { url: `http://127.0.0.1:${server.address().port}/silence.wav`, itag: 1, mime: 'audio/wav', duration_s: 60 };
  else if (method === 'next') result = { tracks: [track(1), track(2)], playlist_id: null };
  else if (method === 'track.like_status' && nowLike) { process.stdout.write(JSON.stringify({id,ok:false,error:{kind:'network',message:'Synthetic like status unavailable',retryable:true}})+'\n'); return; }
  else if (method === 'track.like_status') result = { status: likes.has(params.video_id) ? 'LIKE' : 'INDIFFERENT' };
  else if (method === 'library') result = { items: params.section === 'artists' ? [artist] : params.section === 'albums' ? [album] : params.section === 'songs' ? Array.from({length:20},(_,i)=>({kind:'song',...track(i)})) : [playlist, {...playlist,id:'PLlarge',title:'Fixture large playlist'}, {...playlist,id:'PLempty',title:'Empty playlist'}, {...playlist,id:'PLfail',title:'Failed playlist'}, {...playlist,id:'PLerror',title:'Failure state playlist'}], cursor: null };
  else if (method === 'playlist') {
    if (cancellation && ++playlistCalls > 1) await new Promise(resolve=>setTimeout(resolve,6000));
    if (params.id === 'PLfail' || params.id === 'PLerror') { process.stdout.write(JSON.stringify({id,ok:false,error:{kind:params.id === 'PLerror' ? 'upstream' : 'network',message:'Synthetic playlist failure',retryable:true}})+'\n'); return; }
    result = { id:params.id, title:params.id === 'PLempty' ? 'Empty playlist' : params.id === 'PLlarge' ? 'Fixture large playlist' : 'Fixture playlist', author:'Synthetic silence',description:'Local fixture — no account traffic',track_count:'1500 tracks',thumbnail:thumb,editable:true,entries:params.id === 'PLempty' ? [] : entries(0,params.id === 'PLlarge' ? 1500 : 60).filter(e=>!removed.has(e.set_video_id)),cursor:params.id === 'PLempty' || params.id === 'PLlarge' || (cancellation && playlistCalls > 1) ? null : 'fixture-page-60' };
  }
  else if (method === 'album') result = {id:params.id,title:'After hours',artists:[{name:'Fixture collection',id:null}],year:'2026',album_type:'Album',thumbnail:thumb,track_count:'20 tracks',duration_text:'20 minutes',playlist_id:null,tracks:Array.from({length:20},(_,i)=>track(i)),shelves:[{title:'More from this artist',items:[artist],more:null}]};
  else if (method === 'artist') result = {id:params.id,name:'Fixture artist',description:'Synthetic artist biography',subscribers:'Offline fixture',thumbnail:thumb,shelves:[{title:'Albums',items:[album],more:null},{title:'Playlists',items:[playlist],more:null},{title:'Songs',items:Array.from({length:20},(_,i)=>({kind:'song',...track(i)})),more:null}]};
  else if (method === 'library.history') result = {shelves:[{title:'Recently played',items:Array.from({length:20},(_,i)=>({kind:'song',...track(i)})),more:null}]};
  else if (method === 'more') { const start=Number(params.cursor.split('-').at(-1)); await new Promise(resolve=>setTimeout(resolve,cancellation ? 8000 : 1200)); const end=Math.min(start+60,1500); result={entries:entries(start,end-start),items:[],shelves:[],cursor:end<1500?`fixture-page-${end}`:null}; }

  process.stdout.write(JSON.stringify({ id, ok: true, result }) + '\n');
});
input.on('close', () => server.close(() => process.exit(0)));

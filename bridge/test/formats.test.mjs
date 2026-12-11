import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pickAudioFormat, expiresAt, codecOf } from '../src/formats.mjs';
import { playabilityError, classifyError } from '../src/errors.mjs';

const f = (itag, bitrate, extra = {}) => ({ itag, bitrate, has_audio: true, has_video: false, ...extra });

test('prefers Premium 774 over a higher-bitrate 251', () => {
  assert.equal(pickAudioFormat([f(251, 300000), f(774, 260000), f(140, 130000)]).itag, 774);
});

test('falls back to 141, then 251, then the highest bitrate', () => {
  assert.equal(pickAudioFormat([f(251, 1), f(141, 1)]).itag, 141);
  assert.equal(pickAudioFormat([f(140, 1), f(251, 1)]).itag, 251);
  assert.equal(pickAudioFormat([f(599, 10), f(600, 20)]).itag, 600);
});

test('DRC variants and video formats lose', () => {
  assert.equal(pickAudioFormat([f(774, 1, { is_drc: true }), f(251, 1)]).itag, 251);
  assert.equal(pickAudioFormat([{ itag: 18, has_audio: true, has_video: true }]), null);
});

test('expiresAt and codecOf', () => {
  assert.equal(expiresAt('https://x.googlevideo.com/videoplayback?expire=1791234567'), 1791234567);
  assert.equal(expiresAt('https://x/'), null);
  assert.equal(codecOf('audio/webm; codecs="opus"'), 'opus');
  assert.equal(codecOf(undefined), null);
});

test('playability status mapping', () => {
  assert.equal(playabilityError('LOGIN_REQUIRED', 'Sign in').kind, 'auth_expired');
  assert.equal(playabilityError('UNPLAYABLE', 'blocked').kind, 'unplayable');
  assert.equal(playabilityError('ERROR', 'removed').retryable, false);
});

test('fetch error classification', () => {
  assert.equal(classifyError(Object.assign(new Error('t'), { name: 'TimeoutError' })).kind, 'timeout');
  assert.equal(classifyError(new TypeError('fetch failed')).kind, 'network');
  assert.equal(classifyError(new Error('Request failed with status code 401')).kind, 'auth_expired');
  const other = classifyError(new Error('Request failed with status code 403'));
  assert.equal(other.kind, 'upstream');
  assert.equal(other.retryable, true);
});

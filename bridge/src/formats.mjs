// Premium Opus ~256k, Premium AAC 256k, Opus ~160k, AAC 128k.
const PREFERRED_ITAGS = [774, 141, 251, 140];

export function pickAudioFormat(formats) {
  const audio = formats.filter((f) => f.has_audio && !f.has_video);
  if (!audio.length) return null;
  const rank = (f) => {
    const i = PREFERRED_ITAGS.indexOf(f.itag);
    return i === -1 ? PREFERRED_ITAGS.length : i;
  };
  const rate = (f) => f.average_bitrate ?? f.bitrate ?? 0;
  return [...audio].sort((a, b) => (a.is_drc ? 1 : 0) - (b.is_drc ? 1 : 0) || rank(a) - rank(b) || rate(b) - rate(a))[0];
}

export function expiresAt(url) {
  const v = Number(new URL(url).searchParams.get('expire'));
  return Number.isFinite(v) && v > 0 ? v : null;
}

export function codecOf(mime) {
  return /codecs="([^"]+)"/.exec(mime ?? '')?.[1] ?? null;
}

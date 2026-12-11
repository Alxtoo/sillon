/** youtubei.js Text or string -> trimmed string or null. */
export function textOf(value) {
  if (value == null) return null;
  if (typeof value === 'object' && 'text' in value && value.text == null && !value.runs?.length) return null;
  const text = String(typeof value === 'string' ? value : (value.text ?? value.toString?.() ?? '')).trim();
  return text && text !== '[object Object]' ? text : null;
}

export function largestThumbnail(thumbnails) {
  const list = Array.isArray(thumbnails) ? thumbnails : thumbnails?.contents;
  if (!Array.isArray(list)) return null;
  let best = null;
  for (const thumbnail of list) {
    if (typeof thumbnail?.url !== 'string') continue;
    if (!best || (thumbnail.width ?? 0) > (best.width ?? 0)) best = thumbnail;
  }
  return best?.url ?? null;
}

const STATUSES = new Set(['LIKE', 'DISLIKE', 'INDIFFERENT']);

/** The track's like state from a TrackInfo's player overlay, or null when YouTube sent none. */
export function likeStatusOf(info) {
  const actions = info?.player_overlays?.actions;
  if (!Array.isArray(actions)) return null;
  for (const action of actions) {
    if (action?.type !== 'LikeButton') continue;
    const status = action.like_status;
    if (typeof status === 'string' && STATUSES.has(status)) return status;
  }
  return null;
}

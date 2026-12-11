import { BridgeError } from './protocol.mjs';

export function playabilityError(status, reason = '') {
  const message = `${status}${reason ? `: ${reason}` : ''}`;
  if (status === 'LOGIN_REQUIRED') return new BridgeError('auth_expired', message, false);
  return new BridgeError('unplayable', message, false);
}

export function classifyError(e) {
  if (e instanceof BridgeError) return e;
  const message = e?.message ?? String(e);
  if (e?.name === 'TimeoutError' || e?.name === 'AbortError') return new BridgeError('timeout', message, true);
  if (e instanceof TypeError) return new BridgeError('network', message, true);
  if (/\b401\b/.test(message)) return new BridgeError('auth_expired', message, false);
  return new BridgeError('upstream', message, true);
}

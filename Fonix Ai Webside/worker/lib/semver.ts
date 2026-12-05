// Minimal semver helpers (major.minor.patch[-pre]) matching the CHECK constraints in SQL.

export const VERSION_RE = /^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$/;

export function isVersion(v: unknown): v is string {
  return typeof v === 'string' && v.length <= 40 && VERSION_RE.test(v);
}

/** <0 if a<b, 0 if equal, >0 if a>b. A pre-release sorts below its release. */
export function cmpVersion(a: string, b: string): number {
  const [aCore, aPre = ''] = a.split(/-(.+)/);
  const [bCore, bPre = ''] = b.split(/-(.+)/);
  const pa = aCore.split('.').map((n) => parseInt(n, 10) || 0);
  const pb = bCore.split('.').map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < 3; i++) {
    const d = (pa[i] || 0) - (pb[i] || 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  if (aPre === bPre) return 0;
  if (!aPre) return 1;
  if (!bPre) return -1;
  return aPre < bPre ? -1 : 1;
}

export const isNewer = (remote: string, local: string): boolean => cmpVersion(remote, local) > 0;

export function inRange(app: string, min: string | null | undefined, max: string | null | undefined): boolean {
  if (min && cmpVersion(app, min) < 0) return false;
  if (max && cmpVersion(app, max) > 0) return false;
  return true;
}

/** Stable 0..99 bucket for staged rollouts: same install + same version => same answer. */
export async function rolloutBucket(installId: string, salt: string): Promise<number> {
  const data = new TextEncoder().encode(`${salt}:${installId}`);
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', data));
  const n = ((digest[0] << 24) | (digest[1] << 16) | (digest[2] << 8) | digest[3]) >>> 0;
  return n % 100;
}

/**
 * rollout_percent semantics: 100 = everyone, 0 = nobody. Without an install id
 * the request is treated as "unknown": only 100% rollouts are served.
 */
export async function inRollout(percent: number, installId: string | null, salt: string): Promise<boolean> {
  if (percent >= 100) return true;
  if (percent <= 0 || !installId) return false;
  return (await rolloutBucket(installId, salt)) < percent;
}

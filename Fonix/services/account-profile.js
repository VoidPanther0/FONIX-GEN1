// Title bar ke gol nishan ke liye account ki pehchan: email, naam, tasveer.
//
// ── TASVEER KAHAN SE AATI HAI ───────────────────────────────────────────────
//
// Ab session ek opaque device token hai (Neon Auth sign-in ke baad), JWT nahi.
// Is liye token se claims nahi parhe jaate: profile ka naam/tasveer Worker
// (/api/me/profile) aur saved session ke user_metadata se aate hain.
//
//   - koi network call yahan nahi,
//   - login ka flow nahi chhera,
//   - token badle to profile row khud update ho jati hai.
//
// Token main process se bahar nahi jata. Link sirf `https:` ho to aage jata
// hai, taake `javascript:` ya `file:` jaisa kuch kabhi <img> tak na pohnche.
//
// Signature yahan check NAHI hota, aur zaroorat bhi nahi: ye sirf dikhane ki
// cheez hai. Access ka faisla server karta hai (`access-check`).

const MAX_URL_LENGTH = 2048;
const MAX_NAME_LENGTH = 80;

/** JWT ka beech wala hissa (claims). Parha na jaye to null. */
function decodeClaims(jwt) {
  try {
    const payload = String(jwt || '').split('.')[1];
    if (!payload) return null;
    const claims = JSON.parse(Buffer.from(payload, 'base64url').toString('utf8'));
    return claims && typeof claims === 'object' ? claims : null;
  } catch {
    return null;
  }
}

function httpsUrl(value) {
  if (typeof value !== 'string' || !value || value.length > MAX_URL_LENGTH) return null;
  try {
    const url = new URL(value);
    return url.protocol === 'https:' ? url.href : null;
  } catch {
    return null;
  }
}

function cleanName(value) {
  if (typeof value !== 'string') return null;
  const name = value.replace(/\s+/g, ' ').trim().slice(0, MAX_NAME_LENGTH);
  return name || null;
}

/**
 * @param {{ email?: string, token?: string } | null} auth  auth store ka data
 * @returns {{ email: string, name: string | null, avatarUrl: string | null } | null}
 */
function profileFromAuth(auth) {
  const email = typeof auth?.email === 'string' ? auth.email.trim() : '';
  if (!email) return null;

  const claims = decodeClaims(auth.token);

  // Token kisi aur account ka nikle (aisa hona nahi chahiye, magar file ek
  // adhoore login ke beech bhi reh sakti hai) to us ki tasveer is email ke
  // saath nahi lagti — ghalat chehra dikhana khali harf se kahin bura hai.
  const sameAccount = !claims?.email
    || String(claims.email).trim().toLowerCase() === email.toLowerCase();
  const meta = sameAccount && claims?.user_metadata && typeof claims.user_metadata === 'object'
    ? claims.user_metadata
    : {};

  return {
    email,
    name: cleanName(meta.full_name) || cleanName(meta.name),
    avatarUrl: httpsUrl(meta.avatar_url) || httpsUrl(meta.picture),
  };
}

module.exports = { profileFromAuth };

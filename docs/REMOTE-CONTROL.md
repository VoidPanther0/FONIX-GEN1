# Remote control relay (design)

Status: **Designed, not implemented.** The previous Supabase Realtime relay was retired with Supabase; `Fonix/services/remote-control.js` can no longer connect. No Supabase dependency is to be restored.

## Architecture

```
phone (/app PWA) ──wss──► Cloudflare Worker ──► Durable Object "RemoteRelay:<user id>" ◄──wss── desktop app
                              (auth: cookie or sealed token)        (one per user)                 (auth: device token)
```

- `worker/routes/remote.ts` upgrades `GET /api/remote/desktop` and `GET /api/remote/phone` to WebSockets.
- Desktop auth reuses `getBearerSession` (device token in `device_sessions`). Phone auth reuses the website cookie session, or the short-lived sealed token from `GET /api/auth/remote-token` for the PWA.
- The Worker resolves the user id from the session and forwards to `env.REMOTE_RELAY.get(env.REMOTE_RELAY.idFromName(userId))`. The client can never choose another user's relay.
- `RemoteRelay` is a Durable Object using the hibernatable WebSocket API (`acceptWebSocket`, `webSocketMessage`, `webSocketClose`). It stores the approved phone ids and a small command log in DO storage.
- `wrangler.jsonc` gains the binding and a `new_sqlite_classes` migration for the DO class.

## Pairing, approval and revocation

1. A phone connects with a random `clientId` it keeps in local storage.
2. The relay sends `approval-request {clientId, name}` to the desktop. The existing main-process approval window (`askApproval`) decides - the renderer never decides.
3. `approve` persists `{clientId, name, approvedAt}` in DO storage; `deny` closes the phone socket.
4. Each later phone connection is admitted only if its `clientId` is in that list.
5. Revocation: the desktop sends `revoke {clientId}` (or the account page calls a Worker endpoint that forwards it); the relay deletes the grant and closes the phone socket.
6. Idle sessions expire (existing 30-minute rule), and the desktop can revoke everything by disconnecting.

## Message protocol (bounded)

- Control: `hello`, `approval-request`, `approve`, `deny`, `revoke`, `ready`, `bye`.
- Commands (phone → desktop): `move`, `click`, `scroll`, `type` (≤500 chars), `key` (allow-listed keys/modifiers).
- Media (desktop → phone): `frame` (JPEG, only while `watch` is on).
- Every frame is validated by the existing `handleCommand`; the relay only forwards and enforces size/rate limits (per-user durable limiter). No Neon credentials, device tokens or cookies are ever sent through the relay.

## Security properties

- Relay name derives from the authenticated user id, so one user cannot reach another user's relay.
- Both ends authenticate with existing credentials; the relay holds no database credential.
- A phone must be explicitly approved on the PC and can be revoked; approvals survive reconnects only through DO storage.
- Commands execute in the Electron main process, never in the renderer.

## What remains

Implement the DO class and routes, add the wrangler binding/migration, rewrite `Fonix/services/remote-control.js` as the desktop WebSocket client (approval window reused), update the `/app` PWA phone client, and test pairing/revocation/replay against a deployed staging Worker. This is **blocked** in the current environment: no deployed staging Worker or Cloudflare credentials are available, and the Electron app cannot be exercised safely against the owner's real user data here.

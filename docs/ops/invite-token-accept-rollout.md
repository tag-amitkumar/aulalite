# Contextual invite emails + token-accept: rollout

Design: `docs/superpowers/specs/2026-11-14-contextual-invite-emails-token-accept-design.md`.

## What the flag changes

`INVITE_TOKEN_ACCEPT` (backend env, default **off**; only `1`/`true`/`yes`/`on` turn it on).

| | Flag off (today) | Flag on |
|---|---|---|
| Who sends the mail | Firebase email-link sign-in | Resend (`RESEND_API_KEY`, `RESEND_FROM`) |
| Email content | Firebase's generic template | App-composed: inviter, organisation, course/role/student |
| Link | Firebase continue URL | `{APP_ORIGIN}/accept-invite/<token>` |
| First sign-in | Firebase email link | Token → 15-minute invite session → person sets a password |

All six send sites switch together: course (student/teacher/TA), bulk course, organisation member, parent link, platform-admin owner invite. Accept-by-verified-email for people who already have an account is unchanged.

## Required configuration

| Variable | Required when | Notes |
|---|---|---|
| `RESEND_API_KEY` | flag on | Must already deliver mail. Today invites go through Firebase, so Resend is a **new production dependency**. |
| `RESEND_FROM` | flag on | A sender on a domain verified in the Resend account (SPF/DKIM). |
| `INVITE_SESSION_SECRET` | flag on | At least 32 random characters, **different from `SSO_SESSION_SECRET`**. In production the backend refuses to start without it once the flag is on. Unset in non-production → `POST /v1/invitations/accept-session` answers 503. |
| `INVITE_TOKEN_ACCEPT` | — | The flag itself. |
| `APP_ORIGIN` | always | Base of the accept link; must be the public HTTPS origin. |

All three compose files already pass `INVITE_TOKEN_ACCEPT` and `INVITE_SESSION_SECRET` through to the backend (blank = off).

Firebase must still allow email/password sign-up (the claim step creates the person's password login with `createUserWithEmailAndPassword` and waits for its verification email).

## Cutover order

1. **Migrations** (`20261114000010`, `20261114000020`): additive token columns and lookup functions.
   *Caveat:* course-invite tokens are hashed at rest from `20261114000010` on and existing rows are **not** backfilled, so course-invite links emailed before this deploy stop resolving even with the flag off. Before deploying, list pending course invitations and plan to re-send them (re-sending issues a fresh link):
   `SELECT id, email, course_id, created_at FROM course_invitations WHERE status = 'pending' AND expires_at > now();`
   Member and parent invitations are unaffected (they are accepted by verified email).
2. **Deploy with the flag off.** Behaviour stays identical to today (Firebase links); the new endpoints exist but are unused.
3. **Provision Resend** and prove it: send a real email from the live environment to a mailbox you control, from `RESEND_FROM`. **Resend must be live before the flip**; with the flag on there is no Firebase fallback per send, so if Resend fails the invitation is recorded but its email never arrives (re-send once Resend works).
4. **Set `INVITE_SESSION_SECRET`** (`openssl rand -base64 48`), then **flip `INVITE_TOKEN_ACCEPT=on`** and recreate the backend in a quiet window: no class live (`live_sessions.status = 'live'`), because a backend restart invalidates live/recorded video tokens.
5. **Verify**: invite a throwaway address to a course; the email names the inviter, organisation and course; the link opens `/accept-invite/<token>`, enrols the person, and the password step finishes on "You're all set". Invite an address that already has an account: the page says to sign in, and signing in accepts the invite.
6. **Keep the Firebase path one release** as the fallback: flipping the flag back off restores Firebase links for new invites. Links already emailed under the flag stay valid only while the flag is on (`accept-session` needs `INVITE_SESSION_SECRET`); re-send them after a rollback.

## Known limits

- Organisation-member and parent invitations have no expiry column; their links stay valid until the invitation is accepted or revoked. Course invites honour `expires_at`.
- Re-sending an invitation rotates its token; earlier emails for it stop working.
- `accept-session` is unauthenticated; it is throttled only by the global per-IP limiter when `AULALITE_RATE_LIMIT=on`. Keep that on in production.

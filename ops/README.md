# AulaLite Ops Runbook

## Local Dev

`dioxus-kinetics` is a **public** dependency now, so the build fetches it
anonymously — no `GH_TOKEN` / build-secret setup is required.

```bash
cp .env.example .env
docker compose up -d --build
# docker-compose.override.yml remaps the backend host port 8080 -> 18080
# (8080 is occupied by a local EnterpriseDB on the dev box). In-cluster stays 8080.
curl http://localhost:18080/healthz
curl http://localhost:9997/v3/paths/list
```

```powershell
Copy-Item .env.example .env
docker compose up -d --build
curl http://localhost:18080/healthz
```

Local Docker Desktop uses explicit MediaMTX ports in `docker-compose.yml`.
Production should use host networking for MediaMTX WebRTC UDP/TCP exposure (see
the MediaMTX template in `docker-compose.prod.yml`).

### Build resources (Windows / WSL2)

A bare `docker compose build` builds the backend and frontend images
**concurrently**. Both are heavy Rust/WASM compiles; from a cold cache two
unbounded `rustc` fleets can exhaust the WSL2/Docker Desktop VM, and BuildKit
drops the build's gRPC stream with:

```
failed to receive status: rpc error: code = Unavailable desc = error reading from server: EOF
```

That is a **memory failure, not an auth failure**. The Dockerfiles now cap cargo
parallelism (`CARGO_BUILD_JOBS=4`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1` in the
builder stage) to bound peak RSS so the concurrent build survives. If your box is
still tight on RAM you can additionally:

- build sequentially: `docker compose build backend && docker compose build frontend && docker compose up -d`
- raise the WSL2 memory ceiling in `%UserProfile%\.wslconfig`:

  ```ini
  [wsl2]
  memory=20GB
  ```

  then `wsl --shutdown` and reopen Docker Desktop.

## Dokploy Deployment

1. In Dokploy, create a project named `aulalite-staging` or `aulalite-prod`.
2. Add this repository via Git source.
3. **Use the production compose overlay, not the dev override.** Configure the
   Compose file list as `docker-compose.yml` + `docker-compose.prod.yml` (i.e.
   `docker compose -f docker-compose.yml -f docker-compose.prod.yml up -d`).
   Passing `-f` stops Compose from auto-loading the dev `docker-compose.override.yml`
   (which only exists to remap the backend host port for this dev box). The prod
   overlay un-publishes the datastore/admin ports, disables the RustFS console,
   caps memory, and rotates logs.
4. Set environment variables from `.env.example` in the Dokploy UI. Replace
   **every** placeholder with a per-environment secret. Never commit `.env`. The
   backend refuses to boot in production with default/missing values for the
   RLS role, `JWT_RS256_PRIVATE_KEY_PEM`, `MEDIAMTX_AUTH_SHARED_HEADER`,
   `STRIPE_SECRET_KEY` / `STRIPE_WEBHOOK_SECRET`, and `AWS_ACCESS_KEY_ID` /
   `AWS_SECRET_ACCESS_KEY` (the latter pair also being RustFS's root credentials).
5. Configure domains:
   - `staging.elementors.guru` to the `backend` service on port `8080`.
   - `media-staging.elementors.guru` to MediaMTX HTTP surfaces such as HLS and
     API endpoints.
6. Expose MediaMTX WebRTC UDP/TCP listeners directly on the Dokploy node (Traefik
   does not proxy WebRTC media traffic): uncomment and complete the
   `network_mode: host` template in `docker-compose.prod.yml`, and set
   `MEDIAMTX_PUBLIC_WEBRTC_URL` / `MEDIAMTX_PUBLIC_HLS_URL` to the public media
   hostnames.
7. Configure the backend health check as `/healthz` and enable rollback on
   health-check failure (the frontend now also ships a healthcheck).
8. Deploy through tagged images once CI is green.

> **MediaMTX shared secret.** `MEDIAMTX_AUTH_SHARED_HEADER` is embedded in the
> MediaMTX auth-callback URL and is recoverable from MediaMTX's unauthenticated
> `/v3/config/global/get` (port 9997). The prod overlay does not publish 9997 on
> the host, but if it was ever exposed, rotate the secret.

### Row Level Security (required for real tenant isolation)

Postgres RLS only enforces when the connection role does **not** bypass it. The
default `aulalite` role is the table owner and bypasses RLS, so the backend now
**refuses to boot in production** with that role (tenant isolation would rely on
app-layer checks alone). To enforce DB-level isolation:

1. Run migration `20260517000020_app_role.sql` (creates `aulalite_app`,
   `NOSUPERUSER NOBYPASSRLS`).
2. `ALTER USER aulalite_app WITH PASSWORD '<from your secret store>';`
3. Keep running **migrations** as the owner (`aulalite`), but point the
   backend's runtime `DATABASE_URL` at `aulalite_app`.
4. The background sweeps (auto-end, recording, retention) read across tenants
   via a transaction-local `app.system` GUC + the `system_context_*` policies
   (migration `20260530000030`), so they keep working under `aulalite_app`.

To postpone the cutover and run with the bypassing role anyway, set
`ALLOW_RLS_BYPASS=true` (logged loudly at boot).

## Backups

Configure nightly Dokploy volume backups for:

- `pg_data` — prefer a **logical** `pg_dump` (consistent, restorable across minor
  versions) over a raw volume snapshot of a running Postgres.
- `rustfs_data`
- `mediamtx_recordings`

The off-node backup target is still an open decision from the design spec. Update
this runbook once the target is chosen.

> **Log verbosity in prod.** `.env.example` ships `RUST_LOG=info,backend=debug,sqlx=warn`
> for local debugging. In production set `RUST_LOG=info,sqlx=warn` (the backend
> image already defaults to `info`); the prod overlay rotates container logs
> (`json-file`, 10m × 3) regardless.

## Object storage (RustFS)

RustFS is S3-compatible and replaces MinIO. The backend creates the `aulalite`
bucket automatically on boot (`ensure_bucket`, retried with backoff), so no `mc`
or console step is needed. The console is on `:9001` (login with
`RUSTFS_ACCESS_KEY` / `RUSTFS_SECRET_KEY`, which are sourced from
`AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY`).

**Browser-direct uploads (presigned PUT/GET).** The `/v1/uploads/*` flow mints
presigned URLs the browser uses to PUT/GET bytes directly against the storage
endpoint. For that to work in a deployed environment:

1. `S3_ENDPOINT_URL` must be a URL the **browser** can reach (e.g.
   `https://storage.<domain>`), not the in-cluster `http://rustfs:9000` — the
   SigV4 signature covers the host, so the browser must PUT to the signing host.
2. The bucket needs a CORS policy allowing `PUT`/`GET` from `APP_ORIGIN`. Set it
   with the AWS CLI (RustFS speaks the S3 API):

   ```bash
   aws --endpoint-url "$S3_ENDPOINT_URL" s3api put-bucket-cors \
     --bucket "$S3_BUCKET" --cors-configuration '{
       "CORSRules": [{
         "AllowedOrigins": ["https://app.<domain>"],
         "AllowedMethods": ["PUT", "GET"],
         "AllowedHeaders": ["*"],
         "ExposeHeaders": ["ETag"],
         "MaxAgeSeconds": 3600
       }]
     }'
   ```

In the local Docker stack, `S3_ENDPOINT_URL=http://rustfs:9000` is reachable
only inside the compose network, so browser-direct uploads are exercised in
deployed environments (or via a port-forwarded/host-reachable endpoint).

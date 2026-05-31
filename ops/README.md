# AulaLite Ops Runbook

## Local Dev

```bash
cp .env.example .env
# GH_TOKEN authenticates the private dioxus-kinetics dep for the in-container build.
GH_TOKEN=$(gh auth token) docker compose up -d --build
# docker-compose.override.yml remaps the backend host port 8080 -> 18080
# (8080 is occupied by a local EnterpriseDB on the dev box). In-cluster stays 8080.
curl http://localhost:18080/healthz
curl http://localhost:9997/v3/paths/list
```

> **PowerShell host** (this dev box): the bash `GH_TOKEN=$(…) <cmd>` prefix does
> NOT set an environment variable for the child process — set it as its own
> statement first, or the `gh_token` build secret is empty and the private
> dioxus-kinetics fetch fails with a misleading `revision … not found`.

```powershell
Copy-Item .env.example .env
$env:GH_TOKEN = (gh auth token)   # authenticates the private dioxus-kinetics dep
docker compose up -d --build
curl http://localhost:18080/healthz
# when done, clear the token from the session:
Remove-Item Env:\GH_TOKEN
```

Local Docker Desktop uses explicit MediaMTX ports in `docker-compose.yml`.
Production Dokploy should use host networking for MediaMTX WebRTC UDP/TCP
exposure.

## Dokploy Deployment

1. In Dokploy, create a project named `aulalite-staging` or `aulalite-prod`.
2. Add this repository via Git source.
3. Set environment variables from `.env.example` in the Dokploy UI. Replace
   placeholder values with per-environment secrets. Never commit `.env`.
4. Configure domains:
   - `staging.elementors.guru` to the `backend` service on port `8080`.
   - `media-staging.elementors.guru` to MediaMTX HTTP surfaces such as HLS and
     API endpoints.
5. Expose MediaMTX WebRTC UDP/TCP listeners directly on the Dokploy node. Traefik
   does not proxy WebRTC media traffic.
6. Configure the backend health check as `/healthz` and enable rollback on
   health-check failure.
7. Deploy through tagged images once CI is green.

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

- `pg_data`
- `rustfs_data`
- `mediamtx_recordings`

The backup target is still an open decision from the design spec. Update this
runbook once the target is chosen.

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

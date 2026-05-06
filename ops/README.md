# AulaLite Ops Runbook

## Local Dev

```bash
cp .env.example .env
docker compose up -d
curl http://localhost:8080/healthz
curl http://localhost:9997/v3/paths/list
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

## Backups

Configure nightly Dokploy volume backups for:

- `pg_data`
- `minio_data`
- `mediamtx_recordings`

The backup target is still an open decision from the design spec. Update this
runbook once the target is chosen.

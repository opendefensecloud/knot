# knot

A self-hosted, collaborative knowledge base. Like Notion or Confluence — but your data lives on your hardware, the source is yours to read, and the real-time editor is built on CRDTs (no central operational-transform server to wedge).

- **Backend:** Rust (axum + yrs + sqlx + tokio + mimalloc). Static musl binary, ~20 MB scratch image.
- **Frontend:** React 18 + Tiptap + TanStack Query + Zustand.
- **Storage:** PostgreSQL 18. Single database, no Redis.
- **Auth:** Local credentials (Argon2id) + OIDC (tested against Dex).
- **Deploy:** Helm chart at `deploy/helm/knot/`. Multi-arch image (amd64 + arm64).

## Status

**v0.1** — feature-complete for single-workspace teams; production-ready enough to dogfood. Tagged releases publish a cosign-signed multi-arch image (amd64/arm64) with SBOM + SLSA provenance, plus the Helm chart (PrometheusRule + ServiceMonitor templates). Real-time collaboration — documents and Excalidraw boards — fans out across pods over Postgres `LISTEN/NOTIFY`, so it scales horizontally; the chart defaults to a single replica. See `docs/superpowers/research/` for landed work and scale-out notes.

## Quickstart

```bash
git clone https://github.com/opendefensecloud/knot
cd knot
cp .env.example .env             # local KNOT_* defaults
make compose.up                  # boot Postgres + Dex (+ toxiproxy for e2e)
make install                     # fetch node dependencies
make dev                         # backend + frontend with live reload
```

Open `http://localhost:5173`. The first visit lands on `/setup` — create the workspace owner.

### Requirements

- Rust stable (`rust-toolchain.toml` pins the `stable` channel; edition 2024 needs a recent stable)
- Node 24, latest patch release (not 26.0–26.15.0: CVE-2026-143945)
- pnpm 11 (`corepack enable pnpm` picks the pinned version)
- Docker (for the dev-compose Postgres + Dex)

The Nix flake at `flake.nix` pins all of the above; `direnv allow` is the zero-friction path.

## Run the tests

```bash
make test                # cargo + vitest
make e2e                 # Playwright (needs compose.up)
make lint                # clippy + fmt --check + tsc
```

## Architecture

See `ARCHITECTURE.md` for the one-page system overview. The long-form design spec is at `docs/superpowers/specs/2026-06-01-knot-foundation-design.md`. Plan outcome docs for everything landed since live in `docs/superpowers/research/`.

## Deploy

```bash
helm install knot ./deploy/helm/knot \
  --set database.url='postgres://...' \
  --set session.key="$(openssl rand -base64 32)"
```

See `deploy/helm/knot/README.md` for the full install guide, the external-secret pattern, and OIDC setup.

To connect an AI agent (MCP), see [docs/mcp.md](docs/mcp.md).

To stream page changes to another system, see [docs/change-event-hook.md](docs/change-event-hook.md).

## Observability

- `/api/healthz` — liveness
- `/api/readyz` — readiness (checks DB)
- `:9090/metrics` — Prometheus exposition

Import `deploy/grafana/knot.json` into Grafana 9+. SLOs and error-budget framework at `docs/SLO.md`.

## Contributing

`CONTRIBUTING.md` covers setup, the test infrastructure (no testcontainers — reuse the dev-compose Postgres), the plan-driven workflow, and how to add a migration.

## License

Apache-2.0. See `LICENSE` and `NOTICE`.

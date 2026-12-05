# FullRevenue: open-source, self-hostable alternative to RevenueCat. https://github.com/fullappio/fullrevenue
# Self-host runtime: one static Rust binary (`crates/fr-api-node`), the same axum router the Worker uses.
#
#   docker build -t fullrevenue .
#   docker run -p 8080:8080 -v fullrevenue-data:/data/db \
#     -e FULLREVENUE_DATABASE_URL=/data/db/fullrevenue.db fullrevenue
#
# The database is one SQLite file on a volume (the Worker on Cloudflare runs the same SQL on D1); the
# binary creates the schema on first start. BusyBox is copied for the healthcheck only (distroless has
# no shell); it is never the entrypoint. On Cloudflare Workers, the Leptos dashboard
# (`apps/dashboard-rust`) is served alongside the Worker via `ASSETS`.
FROM rust:1.95-slim AS build
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release -p fr-api-node \
    && mkdir -p /out/archives /out/db

FROM busybox:1.37-musl AS tools

# Match the builder's Debian release: rust:1.95-slim is trixie (glibc 2.38+), so a bookworm
# distroless would fail with `GLIBC_2.38 not found`.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /src/target/release/fullrevenue /fullrevenue
COPY --from=build --chown=65532:65532 /out/archives /data/archives
COPY --from=build --chown=65532:65532 /out/db /data/db
COPY --from=tools /bin/busybox /busybox
ENV PORT=8080
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s CMD ["/busybox", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/healthz"]
USER nonroot:nonroot
ENTRYPOINT ["/fullrevenue"]

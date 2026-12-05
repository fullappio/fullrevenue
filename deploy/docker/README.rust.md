# Rust self-host (Docker Compose)

Runs the Rust port of the API in `crates/fr-api-node` (the same axum router the Worker mounts)
on one SQLite file. The Worker on Cloudflare runs the same SQL on D1. It is the API runtime only: the dashboard and the sign-up flow are not part
of this image yet.

## Quick start

```sh
# once: generate deploy/docker/.env with the two keys
scripts/rust/selfhost-keys.sh --write

docker compose -f deploy/docker/docker-compose.rust.yml up
```

The first `up` builds `deploy/docker/Dockerfile.rust` (context: repository root) and starts the API
on <http://localhost:8080>. On first start the binary creates the schema in
`/data/db/fullrevenue.db`:

```sh
curl -s http://localhost:8080/healthz      # {"ok":true}
curl -s http://localhost:8080/v1/health    # {"status":"ok"}
curl -s http://localhost:8080/auth/config  # {"edition":"self-hosted", ...}
```

`docker compose -f deploy/docker/docker-compose.rust.yml down` stops it; add `--volumes` to delete
the database and archives too.

## Configuration

`scripts/rust/selfhost-keys.sh --write` writes `deploy/docker/.env` (mode 600, already git-ignored):

| Variable | Default | Meaning |
|---|---|---|
| `FULLREVENUE_SIGNING_KEY` | unset | Base64 of a 32-byte Ed25519 seed; signs SDK answers (Trusted Entitlements). Unset leaves signing off. |
| `FULLREVENUE_ENCRYPTION_KEY` | derived from the signing key | Base64 of a 32-byte AES-256-GCM key (comma-separated key ring, first key seals). Seals store credentials and integration secrets. |
| `FULLREVENUE_PORT` | `8080` | Host port for the API. |
| `FULLREVENUE_PUBLIC_URL` | `http://localhost:8080` | Public origin in generated links. |
| `FULLREVENUE_ALLOW_SIGNUP` | `false` | Open sign-up; the self-hosted default keeps only the first account eligible. |
| `FULLREVENUE_IMAGE` | `fullrevenue:latest` | Pin a published image instead of building locally. |

Changing `FULLREVENUE_ENCRYPTION_KEY` makes existing sealed values unreadable. To rotate, set
`NEW,OLD` first, then `NEW` alone. Keep the signing key stable: it also signs archive download
links.

## Schema

The schema is `packages/db/migrations-sqlite/0000_init.sql` (plus `0001_ee.sql` when the enterprise
extension is loaded), generated from the TypeScript server's migrations by `tools/d1/schema.mjs`.
The binary applies it when a table is missing, so a restart runs no DDL and a deployment that later
loads the enterprise extension gets its tables on the next start.

## First account

Sign-up is not ported to Rust yet. Seed the owner directly (the password hash format is
`pbkdf2$<iterations>$<base64 salt>$<base64 hash>`, PBKDF2-HMAC-SHA256):

```sh
HASH="$(node -e '
const { pbkdf2Sync, randomBytes } = require("node:crypto");
const salt = randomBytes(16);
const hash = pbkdf2Sync(process.argv[1], salt, 100000, 32, "sha256");
console.log(`pbkdf2$100000$${salt.toString("base64")}$${hash.toString("base64")}`);
' 'change-me')"

docker run --rm -i --user 65532:65532 -v fullrevenue_fullrevenue-data:/data/db \
  python:3.13-alpine python3 -c 'import sqlite3, sys
db = sqlite3.connect("/data/db/fullrevenue.db", timeout=10)
db.executescript(sys.stdin.read())
db.commit()' <<SQL
insert into users (id, email, name, password_hash)
  values ('usr_owner', 'owner@example.com', 'Owner', '$HASH');
insert into projects (id, name) values ('proj_main', 'My app');
insert into memberships (user_id, project_id, role) values ('usr_owner', 'proj_main', 'admin');
SQL
```

Then `POST /auth/login` with `{"email":"owner@example.com","password":"change-me"}` returns the
`fr_session` cookie the v2 API and the dashboard use.

## Smoke test

```sh
scripts/rust/selfhost-smoke.sh
```

Builds the image, starts this compose file on a free port with freshly generated keys, seeds one
project/app/customer, checks `/healthz`, `/v1/health`, `/auth/config`, a public-key SDK
`GET /v1/subscribers/{id}` and v2 `/v2/projects/{id}/products` after a password login (plus the 401
without the session), then removes every container, volume and the smoke image.

## Ports and volumes

- `${FULLREVENUE_PORT:-8080}` → container `8080` (the API).
- `fullrevenue-data` → `/data/db` (the SQLite file and its `-wal`/`-shm` companions, owned by
  uid 65532).
- `fullrevenue-archives` → `/data/archives` (exports and moves, owned by uid 65532).

Back up the database with SQLite's online backup, for example
`sqlite3 /data/db/fullrevenue.db ".backup /backup/fullrevenue.db"` from a container that mounts the
volume.

# syntax=docker/dockerfile:1

# ---- dev ----------------------------------------------------------
# Vite dev server with HMR. The override bind-mounts apps/web and masks
# node_modules with an anonymous volume (seeded from the deps baked here), so
# the host's macOS node_modules never mixes with the container's.
FROM oven/bun:1 AS dev
WORKDIR /app/apps/web

COPY apps/web/package.json apps/web/bun.lock ./
RUN bun install --frozen-lockfile

# Vite writes its optimizeDeps cache here; the anonymous volume is seeded from
# this directory and the container runs as ${HOST_UID}, so make it writable.
RUN mkdir -p node_modules/.vite && chmod 777 node_modules/.vite

CMD ["bun", "run", "dev", "--host", "0.0.0.0", "--port", "5173"]

# ---- builder ------------------------------------------------------
FROM oven/bun:1 AS builder
WORKDIR /app

COPY apps/web/package.json apps/web/bun.lock ./
RUN bun install --frozen-lockfile

COPY apps/web/ ./
RUN bun run build

# ---- runner -------------------------------------------------------
# This IS the `caddy` service in the base compose: it serves the built UI
# from /srv/ui and reverse-proxies everything else to `proxy:8787`.
FROM caddy:2-alpine AS runner

COPY --from=builder /app/dist /srv/ui
COPY .docker/caddy/Caddyfile /etc/caddy/Caddyfile

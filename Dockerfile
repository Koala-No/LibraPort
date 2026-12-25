FROM node:22-bookworm-slim AS console
WORKDIR /web
RUN npm install -g pnpm@10.28.2
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1.93-bookworm AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY --from=console /web/dist web/dist
COPY src/ src/
RUN cargo build --release --locked --bin libraport

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 git \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir /data && chown 10001:10001 /data
WORKDIR /app
COPY --from=server /src/target/release/libraport /usr/local/bin/
ENV LIBRAPORT_BIND=127.0.0.1:8787 LIBRAPORT_DATA_DIR=/data
USER 10001:10001
ENTRYPOINT ["libraport"]
CMD ["serve"]

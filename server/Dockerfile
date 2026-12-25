# Hangar Backup server: web interface and static binary in a distroless image, unprivileged user.
#
# Build from the repository root:
#   docker build -f server/Dockerfile -t hangar-backup-server .
# The Rust tag names the toolchain of rust-toolchain.toml; raise both together. The digests pin
# the base images (Dependabot proposes new ones).

# The agents of the other systems (ADR 0004). Empty here; the release passes the programs it built
# for Windows and macOS as the build context of this name:
#   docker build -f server/Dockerfile --build-context release-agents=<folder> .
FROM scratch AS release-agents

FROM --platform=$BUILDPLATFORM node:26-alpine@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33 AS web
WORKDIR /web
# The pnpm that `packageManager` in web/package.json names, checked by Corepack against the
# registry's signatures. No prompt: there is nobody to answer it.
ENV COREPACK_ENABLE_DOWNLOAD_PROMPT=0
RUN corepack enable pnpm
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1.100.0-alpine@sha256:8d0e82abfdf9a38071e07cabc5afba4ddbe077631a80e4e742a760c38beadc33 AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
ENV CARGO_PROFILE_RELEASE_LTO=fat \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_STRIP=symbols
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY server/ server/
# The Linux agent of this architecture is built too and handed out by the server (ADR 0004).
COPY agent/Cargo.toml agent/build.rs agent/
COPY agent/src/ agent/src/
# Cargo reads every workspace member; the icon is not built here (Linux has none).
COPY tray/Cargo.toml tray/
RUN mkdir -p tray/src && echo 'fn main() {}' > tray/src/main.rs
COPY --from=web /web/dist web/dist
# The number of commits, shown behind the version: --build-arg HANGAR_BACKUP_BUILD=$(git rev-list --count HEAD)
ARG HANGAR_BACKUP_BUILD=
# The public key of the releases, so the agent can replace itself; empty for a build without that.
ARG HANGAR_BACKUP_UPDATE_KEY=
# The names of ADR 0004: x86_64 or aarch64, as `uname -m` says on Linux.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    arch="$(uname -m)" \
 && case "$arch" in x86_64|aarch64) ;; *) echo "no agent for $arch" >&2; exit 1 ;; esac \
 && cargo build --release --locked --package hangar-backup-server --package hangar-backup-agent \
 && cp target/release/hangar-backup-server /hangar-backup-server \
 && mkdir /empty /agents \
 && cp target/release/hangar-backup-agent "/agents/hangar-backup-agent-linux-$arch" \
 && chmod 0755 /agents "/agents/hangar-backup-agent-linux-$arch"

# The Linux agent alone, so a release can sign it and hand the same bytes to the image:
#   docker build -f server/Dockerfile --target linux-agent --output type=local,dest=<folder> .
FROM scratch AS linux-agent
COPY --from=build /agents/ /

FROM gcr.io/distroless/static-debian13:nonroot@sha256:8ce6dd87e9823c5b48dcfb2c8604714ccb351ce59607327bcc4957448da279b5
LABEL org.opencontainers.image.title="Hangar Backup server" \
      org.opencontainers.image.description="Encrypted backups of Windows, Linux and macOS devices on your own server" \
      org.opencontainers.image.source="https://github.com/feoren/hangar-backup" \
      org.opencontainers.image.licenses="MIT"
COPY --from=build /hangar-backup-server /usr/local/bin/hangar-backup-server
# Owned by root: the server only reads them.
COPY --from=build /agents /agents
COPY --from=release-agents --chmod=0755 / /agents/
COPY LICENSE THIRD_PARTY_LICENSES.md /licenses/
# Backups and key apart (ADR 0001): a stolen backup disk is useless without the key volume.
COPY --from=build --chown=65532:65532 /empty /data
COPY --from=build --chown=65532:65532 /empty /config
# Every interface of the container: the port mapping decides who reaches it.
ENV HANGAR_BACKUP_BIND=0.0.0.0 \
    HANGAR_BACKUP_PORT=8080 \
    HANGAR_BACKUP_DATA=/data \
    HANGAR_BACKUP_CONFIG=/config \
    HANGAR_BACKUP_AGENTS=/agents
VOLUME ["/data", "/config"]
EXPOSE 8080
USER nonroot:nonroot
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/usr/local/bin/hangar-backup-server", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/hangar-backup-server"]
CMD ["serve"]

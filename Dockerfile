# rex-addons for a Linux host, beside rex's own image. Built natively per platform (the
# workflow runs an amd64 and an arm64 runner): rquickjs compiles QuickJS's C, which is slow
# under emulation.
ARG BUILDER=rust:1-bookworm
ARG RUNTIME=debian:bookworm-slim

FROM golang:1.27-bookworm AS platforms
WORKDIR /platforms
COPY platforms/go.mod platforms/go.sum ./
RUN go mod download
COPY platforms/ ./
RUN go test -mod=readonly ./... && CGO_ENABLED=0 go build -mod=readonly -trimpath -o /rex-platforms .
RUN mkdir /licenses && cp "$(go env GOROOT)/LICENSE" /licenses/Go-LICENSE \
 && cd "$(go env GOMODCACHE)" \
 && find . -type f \( -iname 'license*' -o -iname 'notice*' \) -exec cp --parents -t /licenses {} +

FROM ${BUILDER} AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && strip target/release/rex-addons

# bookworm, as the binary was built against its glibc. ffprobe checks each title once, without
# which rex holds every item unshown; ca-certificates for the addons' HTTPS.
FROM ${RUNTIME}
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --user-group --no-create-home --home-dir /data rex-addons \
 && mkdir -p /data && chown rex-addons:rex-addons /data

COPY --from=platforms /rex-platforms /usr/local/bin/rex-platforms
COPY --from=platforms /licenses /usr/share/doc/rex-platforms/licenses
COPY --from=build /src/target/release/rex-addons /usr/local/bin/rex-addons
# Only auto-install the addon that works without configuration. Local Files
# is installed from the official repository when the user has a server.
COPY addons/internet-archive /opt/rex-addons/addons/internet-archive
# Compose can select this bundle explicitly without installing unrelated addons.
COPY addons/zurg /opt/rex-addons/zurg-only/zurg
COPY LICENSE /opt/rex-addons/LICENSE
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh

# No USER: the entrypoint starts as root only to make /data the rex-addons user's, then runs
# rex-addons as that user (docker-entrypoint.sh). A --user start skips both.
VOLUME /data
EXPOSE 32410

# rex and rex-addons share the host's network (both `network_mode: host`), so the defaults
# reach rex at 127.0.0.1:32400 and keep rex-addons on loopback. Arguments given to `docker run`
# or a compose `command:` replace CMD's two flags, so give both when changing one.
ENTRYPOINT ["docker-entrypoint.sh", "rex-addons", "--data", "/data", "--ffprobe", "/usr/bin/ffprobe", "--bundled", "/opt/rex-addons/addons"]
CMD ["--listen", "127.0.0.1:32410", "--rex", "http://127.0.0.1:32400"]

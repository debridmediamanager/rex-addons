# Linux amd64 runtime dependencies for stremio-native/stream-server v0.1.8.
# The operator supplies the pinned executable at /engine, outside this image.
FROM ubuntu@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates ffmpeg libgtk-3-0t64 libtorrent-rasterbar2.0t64 \
    && rm -rf /var/lib/apt/lists/*

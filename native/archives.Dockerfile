# Isolated helper for single-volume media. No plugin or user state in the image.
FROM debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates python3-libarchive-c \
    && rm -rf /var/lib/apt/lists/*

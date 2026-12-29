# syntax=docker/dockerfile:1

FROM rust:1-trixie AS builder
RUN apt-get update && apt-get install -y --no-install-recommends \
    cmake \
    g++ \
    git \
    libclang-dev \
    pkg-config \
    protobuf-compiler \
    libprotobuf-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

# Exclude GUI native bridge from the root workspace build (already excluded in Cargo.toml)
RUN cargo build --release --locked -p hoshina-daemon \
    && strip target/release/hoshina-daemon

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /data /usr/share/hoshina /root/.config/meow \
    && curl -fsSL --retry 3 --retry-delay 2 \
        https://github.com/MetaCubeX/meta-rules-dat/releases/latest/download/country.mmdb \
        -o /usr/share/hoshina/Country.mmdb \
    && curl -fsSL --retry 3 --retry-delay 2 \
        https://github.com/MetaCubeX/meta-rules-dat/releases/latest/download/geosite.dat \
        -o /usr/share/hoshina/geosite.dat \
    && curl -fsSL --retry 3 --retry-delay 2 \
        https://github.com/MetaCubeX/meta-rules-dat/releases/latest/download/GeoLite2-ASN.mmdb \
        -o /usr/share/hoshina/GeoLite2-ASN.mmdb \
    && test -s /usr/share/hoshina/Country.mmdb \
    && test -s /usr/share/hoshina/geosite.dat \
    && test -s /usr/share/hoshina/GeoLite2-ASN.mmdb \
    && cp /usr/share/hoshina/Country.mmdb /usr/share/hoshina/geosite.dat /usr/share/hoshina/GeoLite2-ASN.mmdb /root/.config/meow/

COPY --from=builder /src/target/release/hoshina-daemon /usr/local/bin/hoshina-daemon

WORKDIR /data
ENV BIND_ADDR=0.0.0.0:3001 \
    DATABASE_URL=sqlite:///data/hoshina.db \
    RUST_LOG=info,easytier=warn

VOLUME ["/data"]
EXPOSE 3001 7890 11010/tcp 11010/udp

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:3001/api/health >/dev/null || exit 1

ENTRYPOINT ["hoshina-daemon"]

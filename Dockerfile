FROM rust:1.100-slim-bookworm AS builder
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates && rm -rf /var/lib/apt/lists/*
COPY . .
WORKDIR /build/server
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates git && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home --uid 10001 zera
WORKDIR /app
COPY --from=builder /build/server/target/release/zera-server /usr/local/bin/zera-server
RUN mkdir -p /vault && chown zera:zera /vault
USER zera
ENV ZERA_VAULT=/vault
ENV ZERA_BIND=0.0.0.0:3000
VOLUME /vault
EXPOSE 3000
CMD ["zera-server"]

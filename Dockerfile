# ---- build ----
FROM rust:1-slim AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

# ---- runtime ----
FROM debian:stable-slim
# curl solo para el healthcheck de docker compose
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl \
 && rm -rf /var/lib/apt/lists/*
# el binario corre como usuario sin privilegios
RUN useradd -m -u 10001 cueva
WORKDIR /app
COPY --from=build /src/target/release/cueva /usr/local/bin/cueva
RUN mkdir -p /app/compartidos && chown -R cueva:cueva /app
USER cueva

# NO_OPEN: no hay navegador en el server
ENV PORT=8080 \
    NO_OPEN=1 \
    TTL_DAYS=7 \
    CACHE_SECONDS=600

EXPOSE 8080
VOLUME ["/app/compartidos"]
CMD ["cueva"]

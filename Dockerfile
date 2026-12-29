FROM rust:1.96.0-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY build.rs Cargo.toml Cargo.lock config.example.toml ./
COPY src ./src
COPY web ./web
RUN cargo build --locked --release

FROM debian:bookworm-slim
RUN install -d -o 10001 -g 10001 -m 0700 /data
COPY --from=build /build/target/release/dn7-distribution /usr/local/bin/dn7-distribution
COPY deploy/container.toml /etc/dn7/site.toml
USER 10001:10001
VOLUME ["/data"]
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/dn7-distribution"]
CMD ["serve", "--config", "/etc/dn7/site.toml"]

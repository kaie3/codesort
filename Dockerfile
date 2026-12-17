FROM rust:bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /build/target/release/codesort /usr/local/bin/codesort
WORKDIR /workspace
USER 65534:65534
ENTRYPOINT ["/usr/local/bin/codesort"]


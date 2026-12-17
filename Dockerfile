FROM rust:1.87-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /build/target/release/codesort /usr/local/bin/codesort
WORKDIR /workspace
ENTRYPOINT ["/usr/local/bin/codesort"]


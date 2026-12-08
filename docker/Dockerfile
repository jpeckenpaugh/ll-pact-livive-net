FROM rust:1.82-slim

WORKDIR /app
COPY codec/ ./codec/
COPY examples/ ./examples/
COPY fixtures/ ./fixtures/

RUN cargo test --manifest-path codec/nsc/Cargo.toml --locked && \
    cargo test --manifest-path codec/pact-core/Cargo.toml --locked

CMD ["cargo", "test", "--manifest-path", "codec/pact-core/Cargo.toml", "--locked"]

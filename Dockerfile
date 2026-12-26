# The API as one small Linux program. deploy/pods/README.md says how to run it.
# Always change both Debian versions together: a program built on 13 does not start on 12.
FROM rust:1-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p silicon-starter-api --bin silicon-starter-api \
  && install -D target/release/silicon-starter-api /out/server

FROM debian:13-slim
# git reads the files of a starter out of its bundle.
RUN apt-get update \
  && apt-get install -y --no-install-recommends git ca-certificates \
  && rm -rf /var/lib/apt/lists/* /var/cache/apt/* /var/log/*
COPY --from=build /out/server /server
USER 65532
EXPOSE 8080
ENTRYPOINT ["/server"]

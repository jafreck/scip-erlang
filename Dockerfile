# syntax=docker/dockerfile:1

FROM rust:1.85-bookworm AS builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM erlang:27.3-slim AS runtime

ARG TARGETARCH
ARG ELP_RELEASE=2026-11-30
ARG REBAR3_VERSION=3.24.0

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    case "${TARGETARCH}" in \
        amd64) \
            ELP_ASSET="elp-linux-x86_64-unknown-linux-gnu-otp-27.3.tar.gz"; \
            ELP_SHA256="10b9d523e49033f7ac8e4c4a66c9d1043679175544900b75a9957ddd8324d3c6"; \
            ;; \
        arm64) \
            ELP_ASSET="elp-linux-aarch64-unknown-linux-gnu-otp-27.3.tar.gz"; \
            ELP_SHA256="db251567f81d85b53fcd6811385040cf071ea1693dd9ad0f4f86370e4dd5d01f"; \
            ;; \
        *) echo "Unsupported TARGETARCH: ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/WhatsApp/erlang-language-platform/releases/download/${ELP_RELEASE}/${ELP_ASSET}" \
        -o "/tmp/${ELP_ASSET}"; \
    echo "${ELP_SHA256}  /tmp/${ELP_ASSET}" | sha256sum --check; \
    tar -xzf "/tmp/${ELP_ASSET}" -C /usr/local/bin elp; \
    chmod 0755 /usr/local/bin/elp; \
    rm -f "/tmp/${ELP_ASSET}"; \
    curl -fsSL "https://github.com/erlang/rebar3/releases/download/${REBAR3_VERSION}/rebar3" \
        -o /usr/local/bin/rebar3; \
    echo "d2d31cfb98904b8e4917300a75f870de12cb5167cd6214d1043e973a56668a54  /usr/local/bin/rebar3" | sha256sum --check; \
    chmod 0755 /usr/local/bin/rebar3

COPY --from=builder /build/target/release/scip-erlang /usr/local/bin/scip-erlang

WORKDIR /workspace
ENTRYPOINT ["scip-erlang"]
CMD ["--help"]

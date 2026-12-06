# syntax=docker/dockerfile:1.7

# ==============================================================================
# OpenChat Relay 多阶段非 root 构建镜像
# - 目标运行基线：1 vCPU / 512 MiB RAM
# - 构建上下文：仓库根目录（docker build -f deploy/Dockerfile .）
# ==============================================================================

FROM rust:1-bookworm AS builder

WORKDIR /src

# 先拷贝清单与共享协议/驿站源码，利用构建缓存
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --locked -p weiyi-relay \
    --release \
    --bin weiyi-relay \
    && strip /src/target/release/weiyi-relay

# 最小化非 root 运行时镜像
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 --system weiyi \
    && useradd --uid 10001 --gid 10001 --system --home-dir /nonexistent --shell /usr/sbin/nologin weiyi \
    && mkdir -p /var/lib/weiyi-relay /etc/weiyi-relay /etc/weiyi-relay/tls \
    && chown -R 10001:10001 /var/lib/weiyi-relay /etc/weiyi-relay

COPY --from=builder /src/target/release/weiyi-relay /usr/local/bin/weiyi-relay

# 严禁以 root 运行；数据目录通过独立无备份本地卷挂载
USER 10001:10001
WORKDIR /var/lib/weiyi-relay

EXPOSE 8443

ENV RUST_LOG=info

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/weiyi-relay", "check-health", "--url", "https://127.0.0.1:8443/v1/health", "--insecure-localhost"]

ENTRYPOINT ["/usr/local/bin/weiyi-relay"]
CMD ["serve", "--config", "/etc/weiyi-relay/relay.toml"]

# Dùng cho Northflank (hoặc máy chủ nào chạy Docker). Render vẫn build theo render.yaml.
FROM rust:1-bookworm AS build
WORKDIR /app
# Cài đúng phiên bản Rust ghi trong rust-toolchain.toml, vì ảnh rust:<phiên bản> thường ra chậm hơn bản Rust mới.
COPY rust-toolchain.toml .
RUN rustup toolchain install --profile minimal
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/on-toan-api /usr/local/bin/on-toan-api
USER nobody
ENV PORT=8080 COOKIE_SECURE=true
EXPOSE 8080
CMD ["on-toan-api"]

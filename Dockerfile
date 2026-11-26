FROM rust:1-slim-bookworm AS chef
RUN apt-get update && apt-get install -y --no-install-recommends cmake pkg-config libssl-dev git ca-certificates && rm -rf /var/lib/apt/lists/*
RUN cargo install cargo-chef --locked
WORKDIR /build

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
COPY --from=planner /build/recipe.json recipe.json
# Dependency outputs are ordinary image layers, exported by mode=max GHA caching.
# They survive hosted-runner replacement and web-only source changes.
RUN cargo chef cook --release --locked --recipe-path recipe.json -p collector-server -p collector-media
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY web/dist ./web/dist
RUN cargo build --locked --release -p collector-server -p collector-media

# Keep the DVD build separate from the distribution FFmpeg used for audio.
FROM debian:bookworm-slim AS dvd-decoder
RUN apt-get update && apt-get install -y --no-install-recommends build-essential ca-certificates curl nasm pkg-config xz-utils libdvdread-dev libdvdnav-dev libx264-dev && rm -rf /var/lib/apt/lists/*
WORKDIR /build
# FFmpeg 8.1.2's DVD demuxer uses the language table in minimal builds.
RUN curl --fail --silent --show-error --location --retry 3 https://ffmpeg.org/releases/ffmpeg-8.1.2.tar.xz -o ffmpeg.tar.xz \
    && echo '464beb5e7bf0c311e68b45ae2f04e9cc2af88851abb4082231742a74d97b524c  ffmpeg.tar.xz' | sha256sum -c \
    && tar -xf ffmpeg.tar.xz --strip-components=1 \
    && sed -i '/^OBJS-$(CONFIG_DVDVIDEO_DEMUXER)/s/$/ avlanguage.o/' libavformat/Makefile \
    && ./configure --disable-doc --disable-ffplay --disable-network --disable-autodetect \
        --disable-everything --enable-gpl --enable-libdvdread --enable-libdvdnav --enable-libx264 \
        --enable-protocol=file,pipe --enable-demuxer=dvdvideo,mpegvideo,ac3,dts,mp3 --enable-muxer=mp4 \
        --enable-decoder=mpeg2video,ac3,mp1,mp2,pcm_dvd,dca,dvdsub --enable-encoder=libx264,aac \
        --enable-parser=ac3,mpegaudio,mpegvideo,dca --enable-filter=yadif,overlay,format,scale,aresample \
    && make -j"$(nproc)" ffmpeg ffprobe \
    && ./ffmpeg -hide_banner -demuxers | grep -q dvdvideo

# Optional lean target. The default release image below contains both executables
# so the same immutable release can run the core and isolated media containers.
FROM debian:bookworm-slim AS media
RUN useradd --uid 10001 --create-home collector
COPY --from=builder /build/target/release/collector-media /usr/local/bin/collector-media
USER collector
ENTRYPOINT ["collector-media"]

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 flac opus-tools ffmpeg lsdvd python3 libdvdnav4 libdvdread8 libx264-164 && rm -rf /var/lib/apt/lists/* && useradd --uid 10001 --create-home collector
COPY --from=builder /build/target/release/collector-server /usr/local/bin/junk-collector
COPY --from=builder /build/target/release/collector-media /usr/local/bin/collector-media
COPY --chmod=755 deploy/container/initialize.sh /usr/local/bin/collector-initialize
COPY --chmod=755 deploy/container/initialize-media.sh /usr/local/bin/collector-initialize-media
COPY --chmod=755 deploy/container/install-proxy-config.sh /usr/local/bin/collector-install-proxy-config
COPY --from=dvd-decoder /build/ffmpeg /usr/local/libexec/collector-dvd/ffmpeg
COPY --from=dvd-decoder /build/ffprobe /usr/local/libexec/collector-dvd/ffprobe
ENV COLLECTOR_DVD_FFMPEG=/usr/local/libexec/collector-dvd/ffmpeg \
    COLLECTOR_DVD_FFPROBE=/usr/local/libexec/collector-dvd/ffprobe
LABEL org.opencontainers.image.source="https://github.com/AberrantWolf/junk-collector"
USER collector
WORKDIR /home/collector
EXPOSE 9843 9844 9845/tcp 9845/udp
STOPSIGNAL SIGTERM
ENTRYPOINT ["junk-collector"]
CMD ["--config", "/config/collector.toml", "serve"]

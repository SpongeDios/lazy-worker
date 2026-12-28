# What builds the Ubuntu package of Lazy Worker, for the processor of `--platform`. `scripts/linux-packages.mjs` runs it, and
# `node scripts/linux-packages.mjs --newer-base` changes the exact images that it starts from.
FROM node:22-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e AS node
FROM --platform=$BUILDPLATFORM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS native

FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd
ENV DEBIAN_FRONTEND=noninteractive
# The same libraries as `check-linux` in `.github/workflows/check.yml`, and the tools that its runner already has.
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential ca-certificates cmake curl file git patch \
    libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsecret-1-dev libpipewire-0.3-dev \
    libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libvulkan-dev glslc spirv-headers libclang-dev pkg-config \
    meson ninja-build clang xdg-utils \
  && rm -rf /var/lib/apt/lists/*
# Rosetta does not have the system call that GNU tar 1.35 of Ubuntu opens files with, and dpkg-deb runs tar. So the x64
# image carries the tar of this processor, with its libraries, which have a folder of their own.
COPY --from=native /usr/bin/tar /usr/bin/tar
COPY --from=native /usr/lib/aarch64-linux-gnu /usr/lib/aarch64-linux-gnu
COPY --from=native /usr/lib/ld-linux-aarch64.so.1 /usr/lib/ld-linux-aarch64.so.1
COPY --from=node /usr/local /usr/local
RUN curl --proto =https --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.96.0
ENV PATH=/root/.cargo/bin:$PATH CI=true npm_config_cache=/work/npm npm_config_update_notifier=false
COPY build.sh /usr/local/bin/build-package
ENTRYPOINT ["sh", "/usr/local/bin/build-package"]

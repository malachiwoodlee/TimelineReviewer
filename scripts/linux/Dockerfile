# Linux build image for TimelineReviewer AppImages (spec linux-appimage.md sections 4.2, 4.5, 4.9).
# Built per arch by scripts/release-linux.sh: native arm64, and amd64 under Rosetta.
# Build context is scripts/linux/. No npm token, Node or pnpm ever enters this image (AC-1.4).
#
# BASE_IMAGE_DIGEST in pins.env must match the digest below; release-linux.sh checks it.
FROM ubuntu:22.04@sha256:f64b2ffc2f10ab8f8505aa56b2664bd846cbb9df87c7e2532e30f7667021c0e6

ARG RUST_VERSION
ARG TAURI_CLI_VERSION

ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    RUSTUP_HOME=/opt/rustup \
    CARGO_HOME=/opt/cargo \
    # rust-toolchain.toml lists macOS targets; this variable makes rustup ignore that file.
    RUSTUP_TOOLCHAIN=${RUST_VERSION} \
    XDG_CACHE_HOME=/opt/xdg-cache \
    PATH=/opt/cargo/bin:$PATH

# Tauri prerequisites (Debian tab), minus libxdo-dev: Cargo.lock has no libxdo or openssl-sys,
# but libssl-dev stays because tauri-cli's own build may link it. gnupg checks the runtime
# signature. git, pkg-config and patchelf are what cargo builds and linuxdeploy call out to.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl wget file git gnupg pkg-config patchelf xz-utils unzip \
      build-essential libssl-dev libwebkit2gtk-4.1-dev \
      libayatana-appindicator3-dev librsvg2-dev desktop-file-utils \
 && rm -rf /var/lib/apt/lists/*

COPY pins-rustup.env /usr/local/share/tle/pins-rustup.env

# rustup-init comes from rust-lang's versioned archive, hash-checked against pins-rustup.env.
RUN test -n "$RUST_VERSION" \
 && . /usr/local/share/tle/pins-rustup.env \
 && case "$(uname -m)" in \
      x86_64)  T=x86_64-unknown-linux-gnu;  H=$RUSTUP_INIT_SHA256_x86_64 ;; \
      aarch64) T=aarch64-unknown-linux-gnu; H=$RUSTUP_INIT_SHA256_aarch64 ;; \
      *) echo "unsupported arch" >&2; exit 1 ;; \
    esac \
 && curl -fsSL -o /tmp/rustup-init "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$T/rustup-init" \
 && echo "$H  /tmp/rustup-init" | sha256sum -c - \
 && chmod +x /tmp/rustup-init \
 && /tmp/rustup-init -y --no-modify-path --profile minimal \
      --default-toolchain "$RUST_VERSION" -c rustfmt -c clippy \
 && rm /tmp/rustup-init \
 && rustc -V

# Installing the CLI is the slow layer (minutes, more under Rosetta). pins.env is copied after
# it, so a tool-hash pin change does not reinstall the CLI; only pins-rustup.env, TAURI_CLI_VERSION
# and RUST_VERSION do.
RUN test -n "$TAURI_CLI_VERSION" \
 && CARGO_BUILD_JOBS=4 cargo install tauri-cli --version "$TAURI_CLI_VERSION" --locked \
 && rm -rf /opt/cargo/registry /opt/cargo/git \
 && cargo tauri --version

COPY pins.env /usr/local/share/tle/pins.env
COPY install-tools.sh /usr/local/share/tle/install-tools.sh
RUN /usr/local/share/tle/install-tools.sh

# linuxdeploy-plugin-appimage reads this to use the pinned runtime instead of downloading one.
RUN ln -s "/opt/appimage/runtime-$(uname -m)" /opt/appimage/runtime
ENV LDAI_RUNTIME_FILE=/opt/appimage/runtime

# Package list for the release manifest.
RUN mkdir -p /opt/manifest && dpkg-query -W -f='${Package}=${Version}\n' | sort > /opt/manifest/dpkg.txt \
 && { rustc -V; cargo tauri --version; } > /opt/manifest/versions.txt

WORKDIR /work

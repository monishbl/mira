# Build environment for the Linux release (scripts/build-release.sh).
# Debian 12 has glibc 2.36, so the binary runs on any distro with that or
# newer: Debian 12+, Ubuntu 24.04+, Fedora 37+, Arch.
FROM docker.io/library/debian:12
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl git build-essential cmake pkg-config perl \
      libpulse-dev libusb-1.0-0-dev libudev-dev libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
# The same version as .github/workflows/ci.yml.
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal \
      --component clippy --default-toolchain 1.100.1 --no-modify-path

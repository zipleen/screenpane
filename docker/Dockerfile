# SPDX-License-Identifier: AGPL-3.0-or-later
# ScreenPane build environment. Multi-arch: debian:trixie exists for arm64 and amd64, so the same file builds
# on a Raspberry Pi (arm64, same CPU architecture as the Steam Frame) and on an x86-64 machine.
# It builds and tests the code. Real runs (SteamVR, XR display) still need the Frame.
FROM debian:trixie

ARG RUST_VERSION=1.100.0
ARG DEV_USER=dev
ARG DEV_UID=1000

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl git openssh-server sudo less procps \
        build-essential pkg-config cmake clang libclang-dev \
        libavcodec-dev libavformat-dev libavutil-dev ffmpeg \
        libasound2-dev \
        libvulkan-dev vulkan-tools glslang-tools glslc \
        mesa-vulkan-drivers libxkbcommon-dev \
        libopenxr-dev libopenxr-loader1 \
        libx11-dev libxrandr-dev libxxf86vm-dev \
    && rm -rf /var/lib/apt/lists/*

# Build user with passwordless sudo inside the container only (to add packages while we work).
RUN useradd --create-home --uid "${DEV_UID}" --shell /bin/bash "${DEV_USER}" \
    && echo "${DEV_USER} ALL=(ALL) NOPASSWD:ALL" > "/etc/sudoers.d/${DEV_USER}" \
    && chmod 0440 "/etc/sudoers.d/${DEV_USER}"

# Rust through rustup, pinned. Same toolchain as on the Frame and the Mac (cargo 1.100.0, 2026-11).
USER ${DEV_USER}
RUN curl -sSf --proto '=https' --tlsv1.2 https://sh.rustup.rs -o /tmp/rustup-init.sh \
    && sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain "${RUST_VERSION}" \
         --component clippy,rustfmt \
    && rm /tmp/rustup-init.sh
ENV PATH="/home/${DEV_USER}/.cargo/bin:${PATH}"
# Keep build output off any bind-mounted source folder (some shared folders cannot memory-map files).
ENV CARGO_TARGET_DIR=/home/${DEV_USER}/target
RUN echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> "/home/${DEV_USER}/.profile" \
    && echo "export CARGO_TARGET_DIR=/home/${DEV_USER}/target" >> "/home/${DEV_USER}/.profile"

USER root
# sshd: key login only, no root login, no passwords.
RUN mkdir -p /run/sshd /etc/ssh/keys \
    && rm -f /etc/ssh/ssh_host_* \
    && printf '%s\n' \
        'HostKey /etc/ssh/keys/ssh_host_ed25519_key' \
        'PermitRootLogin no' \
        'PasswordAuthentication no' \
        'KbdInteractiveAuthentication no' \
        'PubkeyAuthentication yes' \
        "AllowUsers ${DEV_USER}" \
        'X11Forwarding no' \
        > /etc/ssh/sshd_config.d/screenpane.conf
COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 0755 /usr/local/bin/entrypoint.sh
ENV DEV_USER=${DEV_USER}

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]

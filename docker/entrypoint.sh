#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Installs the public key(s) from SSH_AUTHORIZED_KEYS for the build user, keeps one SSH host key in a volume
# (so its fingerprint does not change on restart), then runs sshd in the foreground.
set -eu
USER_HOME=$(getent passwd "$DEV_USER" | cut -d: -f6)

if [ -z "${SSH_AUTHORIZED_KEYS:-}" ]; then
    echo "SSH_AUTHORIZED_KEYS is empty: set it in docker-compose.yml (public keys only)." >&2
    exit 1
fi
install -d -m 0700 -o "$DEV_USER" -g "$DEV_USER" "$USER_HOME/.ssh"
printf '%s\n' "$SSH_AUTHORIZED_KEYS" > "$USER_HOME/.ssh/authorized_keys"
chown "$DEV_USER:$DEV_USER" "$USER_HOME/.ssh/authorized_keys"
chmod 0600 "$USER_HOME/.ssh/authorized_keys"

# Docker creates missing bind-mount folders as root: give the build user its cache folders.
# The source folder (~/work/screenpane) is never chowned: it belongs to the host user (match DEV_UID).
for d in "$USER_HOME/work" "$USER_HOME/target" "$USER_HOME/.cargo/registry" "$USER_HOME/.cargo/git"; do
    mkdir -p "$d"
    [ "$(stat -c %u "$d")" = "$(id -u "$DEV_USER")" ] || chown "$DEV_USER:$DEV_USER" "$d"
done

if [ ! -f /etc/ssh/keys/ssh_host_ed25519_key ]; then
    ssh-keygen -q -t ed25519 -N '' -f /etc/ssh/keys/ssh_host_ed25519_key
fi
echo "SSH host key fingerprint:"
ssh-keygen -l -f /etc/ssh/keys/ssh_host_ed25519_key.pub

exec /usr/sbin/sshd -D -e

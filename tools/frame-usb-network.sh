#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Keeps the Frame's USB cable network up (docs/testing.md, "Mac on a USB cable"). SteamOS (devkit mode) makes the
# USB-C port a network card with DHCP, but adbd on the same port crashes when the computer does not speak ADB and
# takes the network card down with it. This turns adbd off for good (masked in /etc, kept across reboots and
# updates) and restarts the USB network. Asks for the Frame's sudo password.
#   tools/frame-usb-network.sh          turn adbd off, USB network on
#   tools/frame-usb-network.sh undo     turn adbd on again (SteamOS default)
# FRAME (default steamos@frame.local) selects the target.
set -eu
FRAME=${FRAME:-steamos@frame.local}
case "${1:-on}" in
  on)
    ssh -t "$FRAME" "sudo systemctl unmask --runtime adbd.service adbd-pre.service 2>/dev/null; \
      sudo systemctl mask adbd.service adbd-pre.service && sudo systemctl reset-failed && \
      sudo systemctl restart usb-gadget-init usb-ncm-gadget@usb0 usb-gadget && \
      systemctl is-active usb-gadget usb-ncm-dnsmasq@usb0"
    echo "USB network on; plug the Frame into the Mac: the Mac gets 10.86.200.234"
    ;;
  undo)
    ssh -t "$FRAME" "sudo systemctl unmask adbd.service adbd-pre.service && sudo systemctl reset-failed && \
      sudo systemctl restart usb-gadget-init adbd-pre adbd usb-ncm-gadget@usb0 usb-gadget"
    echo "adbd on again (SteamOS default)"
    ;;
  *) echo "usage: $0 [on|undo]" >&2; exit 2 ;;
esac

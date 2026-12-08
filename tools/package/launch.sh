#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# The start command that Frameloader and Frame Control look for.
exec "$(dirname "$(readlink -f "$0")")/ScreenPane" "$@"

#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ]; then
    echo "Usage: $0 <gui-command...>" >&2
    exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/src/pkg"
printf '#!/bin/sh\necho rustyrar-ok\n' > "$work/src/pkg/run.sh"
chmod 755 "$work/src/pkg/run.sh"
ln -s run.sh "$work/src/pkg/link"

tar -C "$work/src" -cJf "$work/bundle.tar.xz" pkg

timeout 60 "$@" extract --to-folder "$work/bundle.tar.xz"

out="$work/bundle/pkg"
[ "$(readlink "$out/link")" = "run.sh" ]
[ "$("$out/link")" = "rustyrar-ok" ]

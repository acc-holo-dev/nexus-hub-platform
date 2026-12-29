#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")/source"
if [ "$#" -eq 0 ]; then
    set -- serve
fi
exec cargo run --locked -- "$@"

#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")/source"
if [ "$#" -eq 0 ]; then
    set -- serve
fi
if [ "$1" = "finance-demo" ]; then
    shift
    exec python3 tests/finance_acceptance.py "$@"
fi
exec cargo run --locked -- "$@"

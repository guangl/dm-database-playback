#!/bin/sh
set -eu
# Usage: sh build.sh DRIVER_MODULE_DIRECTORY VERSION OUTPUT.so
test "$#" -eq 3 || { echo "usage: build.sh DRIVER_MODULE_DIRECTORY VERSION OUTPUT.so" >&2; exit 2; }
driver=$(cd "$1" && pwd)
template=$(cd "$(dirname "$0")" && pwd)/main.go.in
case "$3" in /*) output=$3;; *) output=$PWD/$3;; esac
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
module=$(cd "$driver" && go list -m -f '{{.Path}}')
cd "$dir"
go mod init playback/adapter
sed "s|DRIVER_MODULE|$module|" "$template" > main.go
go mod edit "-replace=$module=$driver"
go mod tidy
flags="-X main.Version=$2"
if [ "$(go env GOOS)" = darwin ]; then
    flags="$flags -extldflags=-Wl,-no_fixup_chains"
fi
go build -buildmode=plugin -ldflags "$flags" -o "$output" .

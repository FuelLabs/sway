#!/usr/bin/env bash

# Checks that the `RUST_VERSION` of every workflow and the Rust version of
# the image in `deployment/Dockerfile` are the `channel` of `rust-toolchain.toml`.
#
# `rust-toolchain.toml` overrides the default toolchain for every `cargo` run
# in the repository. If a workflow or the image installed a different version,
# its builds would silently run with the one from `rust-toolchain.toml`.

set -euo pipefail

dockerfile="deployment/Dockerfile"

channel="$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' rust-toolchain.toml)"

if [[ -z "$channel" ]]; then
    echo "error: no \`channel\` found in rust-toolchain.toml" >&2
    exit 1
fi

status=0

# Checks the `<line>:<version>` lines read from stdin, found in the file `$1`
# under the name `$2`. There must be at least one.
check_versions() {
    local file="$1" name="$2" found=0 line version

    while IFS=: read -r line version; do
        found=1
        if [[ "$version" != "$channel" ]]; then
            echo "error: $file:$line: $name is $version, but rust-toolchain.toml has $channel" >&2
            status=1
        fi
    done

    if [[ "$found" -eq 0 ]]; then
        echo "error: $file: $name not found" >&2
        status=1
    fi
}

for workflow in $(grep -l '^ *RUST_VERSION:' .github/workflows/*.yml); do
    check_versions "$workflow" "RUST_VERSION" < <(
        grep -n '^ *RUST_VERSION:' "$workflow" |
            sed 's/^\([0-9]*\): *RUST_VERSION: *\([^ #]*\).*/\1:\2/'
    )
done

# The image tag has the form `latest-rust-<version>`.
check_versions "$dockerfile" "Rust version of the image" < <(
    grep -n '^FROM .*:latest-rust-' "$dockerfile" |
        sed 's/^\([0-9]*\):FROM .*:latest-rust-\([^ ]*\).*/\1:\2/'
)

if [[ "$status" -eq 0 ]]; then
    echo "The workflows and $dockerfile use Rust $channel."
fi

exit "$status"

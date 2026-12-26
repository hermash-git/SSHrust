#!/bin/sh
# Builds the Tailscale plugin from this checkout and copies it where SSHRUST looks for
# plugins on Linux and macOS. For testing before it is published. The Docker plugin has its
# own repository and script: https://github.com/hermash-git/sshrust-docker
# Run from anywhere:  sh scripts/install-dev-plugins.sh
set -eu
cd "$(dirname "$0")/.."

rustup target add wasm32-unknown-unknown
cargo build --release -p sshrust-plugin-tailscale --target wasm32-unknown-unknown

if [ "$(uname)" = Darwin ]; then
    root="$HOME/Library/Application Support/sshrust/plugins"
else
    root="${XDG_DATA_HOME:-$HOME/.local/share}/sshrust/plugins"
fi
for id in tailscale; do
    mkdir -p "$root/$id"
    cp "plugins/$id/plugin.toml" "$root/$id/plugin.toml"
    cp "target/wasm32-unknown-unknown/release/sshrust_plugin_$id.wasm" "$root/$id/plugin.wasm"
    echo "installed $id in $root/$id"
done
echo "Open SSHRUST > Plugins > Refresh, then authorise each plugin."

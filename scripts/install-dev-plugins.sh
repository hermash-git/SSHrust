#!/bin/sh
# Builds the Docker and Tailscale plugins from this checkout and copies them where
# SSHRUST looks for plugins on Linux and macOS. For testing before they are published.
# Run from anywhere:  sh scripts/install-dev-plugins.sh
set -eu
cd "$(dirname "$0")/.."

rustup target add wasm32-unknown-unknown
cargo build --release -p sshrust-plugin-docker -p sshrust-plugin-tailscale --target wasm32-unknown-unknown

if [ "$(uname)" = Darwin ]; then
    root="$HOME/Library/Application Support/sshrust/plugins"
else
    root="${XDG_DATA_HOME:-$HOME/.local/share}/sshrust/plugins"
fi
for id in docker tailscale; do
    mkdir -p "$root/$id"
    cp "plugins/$id/plugin.toml" "$root/$id/plugin.toml"
    cp "target/wasm32-unknown-unknown/release/sshrust_plugin_$id.wasm" "$root/$id/plugin.wasm"
    echo "installed $id in $root/$id"
done
echo "Open SSHRUST > Plugins > Refresh, then authorise each plugin."

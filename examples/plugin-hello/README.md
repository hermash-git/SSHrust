# Example plugin “Hello”

A counter kept between launches (`storage`), your host list (`hosts.read`) and a note.
Plugin API 0.1 is **unstable**.

Build and install (Linux; on macOS and Windows the data folder differs, see Settings › Plugins):

```sh
rustup target add wasm32-unknown-unknown
cargo build -p sshrust-plugin-hello --release --target wasm32-unknown-unknown
mkdir -p ~/.local/share/sshrust/plugins/hello
cp examples/plugin-hello/plugin.toml ~/.local/share/sshrust/plugins/hello/
cp target/wasm32-unknown-unknown/release/sshrust_plugin_hello.wasm \
   ~/.local/share/sshrust/plugins/hello/plugin.wasm
```

Then open Settings › Plugins, review the permissions and allow the plugin: a “Hello” section
appears under “Plugins” in the sidebar.

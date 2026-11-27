# GitHub repo (example Mira plugin)

A widget with a repo's stars/forks/issues and an "Open repo" action.
Shows the plugin contract: `widget` and `action` take JSON
(`{settings, widget|action, args}`) and return JSON.

```sh
cargo build --release --target wasm32-unknown-unknown
mkdir -p ~/.config/mira/plugins/github-repo
cp mira-plugin.json ~/.config/mira/plugins/github-repo/
cp target/wasm32-unknown-unknown/release/mira_plugin_github_repo.wasm ~/.config/mira/plugins/github-repo/plugin.wasm
# then: admin panel → Integrations → Reload plugins
```

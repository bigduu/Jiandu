# @bigduu/jiandu

Node launcher for [Jiandu](https://github.com/bigduu/Jiandu) (简牍), a local
shared-memory MCP server. On install, or on first launch if install scripts
were skipped, it downloads the prebuilt **v0.10.1** GitHub Release binary for
this machine and checks the archive against the release `SHA256SUMS`.

Homebrew and `cargo install jiandu-mcp --locked` remain
available. Both build from source and need Rust 1.95 or newer. This package
does not include the Rust source.

MCP Registry name: `io.github.bigduu/jiandu`.

## Install or update the standalone CLI

Use Node.js 18 or newer. Update with `npm update -g @bigduu/jiandu`.
After installation, use `npm ls` to check the package version and `jiandu --help` to check startup.

```sh
npm install --global @bigduu/jiandu@latest
npm ls --global --depth=0 @bigduu/jiandu
jiandu --help
```

To try the CLI without a global install, run `npx -y @bigduu/jiandu --help`.
Updating this launcher leaves the signed Bamboo plugin `@bigduu/jiandu-plugin`
and the executable bundled with the macOS desktop app `Jiandu.app` unchanged.

| Platform | Release asset |
| --- | --- |
| macOS (Apple Silicon and Intel) | `jiandu-v0.10.1-universal-apple-darwin.tar.gz` |
| Windows x64 | `jiandu-v0.10.1-x86_64-pc-windows-msvc.zip` |
| Linux x64 (glibc 2.35 or newer) | `jiandu-v0.10.1-x86_64-unknown-linux-gnu.tar.gz` |
| Windows ARM64, Linux ARM64, and other machines | No release asset is available |

For an MCP client, pass `-y` so `npx` does not prompt, and pass the same
`--data-dir` to every client that should share memory:

```json
{
  "mcpServers": {
    "jiandu": {
      "command": "npx",
      "args": ["-y", "@bigduu/jiandu", "--data-dir", "/absolute/path/to/.jiandu"]
    }
  }
}
```

The macOS binary is ad-hoc signed, not notarized, so Gatekeeper can block the
first run. Windows binaries are not Authenticode-signed. See the
[install guide](https://github.com/bigduu/Jiandu#install)
([简体中文](https://github.com/bigduu/Jiandu/blob/main/README.zh-CN.md#%E5%AE%89%E8%A3%85)).

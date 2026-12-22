<img align="right" src="assets/jiandu-icon.png" width="80" height="80" alt="">

# 简牍 Jiandu

[安装](#安装) · [接入助手](#接入你的-agent) · [控制台](#本地控制台) · [评测](#记忆检索评测) · [English](README.md)

**在 Claude Code 里记下项目决定，换到 Codex 也能查到。** 简牍是一款本地 MCP 记忆服务，也支持 Cursor 和 Claude Desktop。多个助手可以共享项目知识，各自保留独立的会话笔记。

![流程示意。Claude Code 记下周五发布的约定，Codex 从同一项目中查到这条记忆。](docs/demos/project-memory-zh.svg)

*示例中，两个助手使用同一个本地目录和项目 ID。*

简牍把记忆保存在本地文件中。默认使用 BM25 检索，支持中日韩文本，无需模型或向量数据库。

## 安装

使用 Node.js 18 及以上版本，支持 macOS（Apple Silicon 或 Intel）、Windows x64 和 Linux x64（glibc 2.35 及以上）。

```sh
npm install --global @bigduu/jiandu@latest
jiandu --version
```

启动器会下载并校验对应的[发布包](https://github.com/bigduu/Jiandu/releases/latest)。安装命令行工具后，还需要在助手里配置 MCP。

## 接入你的 agent

让两个客户端使用**相同的数据目录绝对路径和项目 ID**，再分别设置**不同的会话 ID**。请把示例路径换成你电脑上的实际路径。在 macOS 或 Linux 上，可以用 `which jiandu` 查看程序路径。

<details>
<summary>Claude Code · Codex · Cursor · Claude Desktop</summary>

**Claude Code：**

```sh
claude mcp add --scope user jiandu -- /opt/homebrew/bin/jiandu \
  --data-dir "$HOME/.jiandu" --project-id my-app --session-id claude-code
```

**Codex**（`~/.codex/config.toml`）：

```toml
[mcp_servers.jiandu]
command = "/opt/homebrew/bin/jiandu"
args = ["--data-dir", "/Users/you/.jiandu", "--project-id", "my-app", "--session-id", "codex"]
```

**Cursor**（`~/.cursor/mcp.json`）/ **Claude Desktop**（`claude_desktop_config.json`）：

```json
{
  "mcpServers": {
    "jiandu": {
      "command": "/opt/homebrew/bin/jiandu",
      "args": ["--data-dir", "/Users/you/.jiandu", "--project-id", "my-app", "--session-id", "cursor"]
    }
  }
}
```

对于通用 MCP 客户端，一个进程只服务一个项目。不加 `--project-id` 时，通用 MCP 客户端只能使用
全局记忆：项目相关操作会直接报错，而不是去猜项目。有多个项目时，每个项目加一条服务配置，或者给
每个项目单独写 `.cursor/mcp.json` / 用 `claude mcp add --scope project` 添加。

</details>

在测试项目中连接两个客户端，试一次跨助手检索。

1. 在 Claude Code 里说「用简牍的项目记忆记下，我们只在周五发布。」
2. 在 Codex 新建会话，问「查一下简牍里的项目记忆，我们什么时候发布？」
3. 核对读到的记录是否写着**只在周五发布**。如果简牍提示缺少词法索引，再通过 MCP 对同一授权范围执行 `rebuild` 并重新查询。

## 本地控制台

将路径换成上面配置的数据目录，运行 `jiandu ui --data-dir /absolute/path/to/.jiandu`，打开终端显示的本机地址。

![在四条项目记忆中搜索「发布」，打开「发布窗口」，核实只在周五发布的约定。](docs/demos/memory-console-zh.gif)

这是简牍 0.10.2 只读控制台的实录。先通过 MCP 在独立目录中写入四条示例记忆，再到控制台搜索和核对原文。顶部字幕说明每一步。

[静态图](docs/demos/memory-console-zh.png) · [准备示例数据](docs/demos/seed-memory-demo.py) · [录制脚本](docs/demos/record-console.cjs)

## 记忆检索评测

如果一项决定写在长对话的末尾，下一次提问还能找到它吗？在 LongMemEval-S 上，简牍 v0.7.0 用前三条结果找齐了 **345/470 道题**所需的全部会话，比 v0.6.0 多 102 道。检索只在本地运行，无需模型、向量库或翻译词典。

| 证据检索指标 | v0.6.0 | v0.7.0 |
| --- | ---: | ---: |
| LongMemEval-S · 前三条找齐所有标注会话 | 51.7%（243/470） | **73.4%（345/470）** |
| LongMemEval-S · 前三条至少命中一个标注会话 | 77.2%（363/470） | **92.8%（436/470）** |
| LoCoMo · 前三条找齐所有标注发言 | 39.5%（606/1,533） | 39.5%（606/1,533） |

长记录的正文词项现在可以参与检索，每条记录仍只占一个结果位置。升级后，对已获授权的范围调用一次 `rebuild` 即可更新旧索引。命中来源只说明找到了证据所在的记录，回答是否正确还取决于读取和推理。

<details>
<summary>评测方法、跨语言限制与复现命令</summary>

每次会话或发言各建一条索引记录，使用原始问题调用 MCP `memory` 的 `query` 操作，按标注来源 ID 评分。脚本预建词法索引，只在评分时使用答案标签。[LongMemEval-S](https://github.com/xiaowu0162/LongMemEval) 共 500 题，排除 30 道拒答题。[LoCoMo](https://github.com/snap-research/locomo) 共 1,986 题，排除 446 道对抗题和 7 道缺失或无效标注题。这里报告的是本地检索实验，未执行完整问答流程。

另一组中英文合成开发集在不传别名时，816 道正例的平均 Recall@5 为 37.7%，其中同语言为 97.9%，去掉共同服务名的跨语言题为 0/48。简牍不会自动翻译，宿主可[为本次查询提供译词](#由调用方提供检索词)。未使用针对题目编写的词典。

将 [longmemeval_s_cleaned.json](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/blob/main/longmemeval_s_cleaned.json) 和 [locomo10.json](https://github.com/snap-research/locomo/blob/3eb6f2c585f5e1699204e3c3bdf7adc5c28cb376/data/locomo10.json) 放在 `data/`。在 v0.7.0 仓库根目录运行以下命令，使用 Python 3.11 或更新版本和新的输出路径。[评测脚本](scripts/public_recall.py) 会校验数据文件的 SHA-256。

```sh
cargo build --release --locked -p jiandu-mcp
cargo build --release --locked -p jiandu-memory --example seed_recall
python3 scripts/public_recall.py --data data --output recall-results
python3 scripts/multilingual_recall.py --binary target/release/jiandu --output bilingual.json
```

</details>

## 参考手册

<details>
<summary>Jiandu.app、其他安装方式和 Bodhi 连接器</summary>

### macOS 桌面应用 Jiandu.app

macOS 11 及以上版本可从提供桌面应用的发布页下载通用版 `development-app.dmg` 或
`development-app.zip`。请先用对应的 `.sha256` 文件核对下载，再把 **Jiandu.app**
拖入「应用程序」并从那里打开。开发构建使用 ad-hoc 签名，未经 Apple 公证，Gatekeeper 可能拦截下载的应用。

提供 `bamboo-desktop.json` 的桌面版本支持 Bamboo 使用 Jiandu 发布者公钥验证应用 ZIP。
Ed25519 签名覆盖 `payload` 字符串的完整 UTF-8 字节，包括末尾换行符。
`bamboo-desktop-release/v1` 记录了 Jiandu 标识、发布版本和 ZIP 的 SHA-256。旧版本可能没有这份独立签名文件。

应用内置只读记忆控制台。关闭窗口时，专用的本地回环服务也会退出。默认目录为 `~/.jiandu`。
如需查看 Bamboo 使用的记忆，在「记忆 → 选择记忆目录…」中选择 Bamboo 的 Jiandu MCP
配置里 `--data-dir` 指向的目录。应用不会自动导入或迁移数据。
「记忆 → 复制 MCP 配置」可复制当前目录和应用内置的 `Contents/Helpers/jiandu` 绝对路径。
其他 MCP 客户端可在窗口关闭时调用它。移动应用或更换目录后请重新复制配置。

本地构建需要 Xcode、Python 3.12 和 Rust 1.95 或以上版本。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
python3 -B scripts/package_desktop.py --output target/desktop
```

### 命令行

使用 Node.js 18 或更新版本即可全局安装独立 CLI。以后用 `npm update -g @bigduu/jiandu` 更新。
用 `jiandu --version` 或 `jiandu -V` 查看版本。命令输出版本号后立即退出，不会打开记忆库。

```sh
npm install --global @bigduu/jiandu@latest
jiandu --version
jiandu --help
```

启动器在安装或首次运行时从 GitHub Releases 下载对应版本，用 `SHA256SUMS` 校验。
支持 macOS（Apple Silicon 和 Intel）、Windows x64 和 Linux x64（glibc 2.35 及以上）。
Windows 和 Linux 暂无 ARM64 版本。Bamboo 通过 Bodhi 单独管理签名插件
`@bigduu/jiandu-plugin`，macOS 桌面应用也自带可执行文件。更新全局 CLI 不会更新这两者。

### 其他命令行安装方式

可以下载 macOS 通用版、Windows x64 或 Linux x64 的预编译压缩包。解压前用发布附带的 `SHA256SUMS`
核对 SHA-256。 [GitHub Releases](https://github.com/bigduu/Jiandu/releases/latest)

`cargo install` 从源码构建，需要 Rust 1.95 或更新版本。Homebrew 公式使用自己锁定的源码标签。

```sh
# Homebrew
brew tap bigduu/tap
brew install bigduu/tap/jiandu

# crates.io
cargo install jiandu-mcp --locked
```

可执行文件名是 `jiandu`，可以用 `jiandu --help` 检查。安装不会启动任何服务，也不会配置任何 MCP
客户端。用 `which jiandu` 查看绝对路径（Homebrew 在 Apple Silicon 上通常是
`/opt/homebrew/bin/jiandu`，Intel Mac 上通常是 `/usr/local/bin/jiandu`）。如果 MCP 客户端不能
回答安装提示，请给 `npx` 加上 `-y`，并让每个需要共享记忆的客户端使用同一个 `--data-dir`：

```json
{
  "mcpServers": {
    "jiandu": {
      "command": "npx",
      "args": ["-y", "@bigduu/jiandu", "--data-dir", "/Users/you/.jiandu", "--project-id", "my-app", "--session-id", "cursor"]
    }
  }
}
```

### Bodhi 可选插件连接器

Bodhi 的内置记忆不依赖单独安装 Jiandu CLI。本源码还提供了[可选插件生产流程](docs/optional-plugin.md)，
生成固定版本的 macOS 通用、Windows x86_64 和 Linux x86_64 下载包，供其他 MCP 客户端使用。
安装只添加独立命令，不会在 Bamboo 中重复注册记忆服务。候选包必须经过单独的新版本发布与插件目录审核，
才能在 Bodhi 中供用户下载；这次源码变更不代表新下载版本已经可用。卸载连接器会保留权威数据根目录
`~/.jiandu`。外部客户端按 Bamboo 的实际数据目录和文档中的平台路径拼出可执行文件绝对路径，
并由宿主提供项目和会话权限上下文；可复制路径的界面属于后续接入工作。

</details>

<details>
<summary>版本记录和组件</summary>

## 选择版本

| 途径 | 可用的功能 |
| --- | --- |
| `0.10.2` | 支持 `jiandu --version` 和 `jiandu -V`，macOS 发布包新增独立的 Jiandu.app。 |
| `0.10.1` | 对插件发布信息签名，Bamboo 可独立验证 npm 更新。 |
| `0.10.0` | 宿主可通过 `jiandu passages` 按词元预算筛选原文片段并去重。 |
| `0.9.0` | 签名插件的 `jiandu passages` 支持按需调用 Bamboo 共享的 MiniLM 编码器进行中英双语检索。不可用时回退到词法检索。模型文件单独安装。 |
| `0.8.0` | 受信任的插件宿主可用 `jiandu host-v1 --data-dir /absolute/path` 启动私有 JSON Lines 管道。数据目录在启动时固定，每次请求可绑定项目和分区。维护操作独立于 MCP，宿主不能将模型输入直接转发给此管道。 |
| `0.7.0` | 长记忆全文词项检索、单次查询别名和更精确的经验触发。 |
| `0.6.0` | 支持反思、经验召回、结果验证和过期衰减，无需向量模型。 |
| `0.5.2` | 加快重复词法检索和按时间粒度筛选的首查。基准可对照旧版核对检索结果与排序。 |
| `0.5.1` | 在写入、拆分和合并时拒绝在 Global 创建项目主题。 |
| `0.5.0` | 本地控制台支持浏览分区记忆和修订历史，并可通过 MCP 恢复持久记忆的旧版本。 |
| `0.4.0` | 由宿主授权项目和分区后可使用分区记忆。 |
| `0.3.3` | stdio MCP 共享记忆、Dream 快照、Bamboo 导入、只读控制台和逐次调用的项目及会话身份。 |
| `main` | 最新发布之后的改动可从源码构建。 |

源码构建所需的最低 Rust 版本见 [Cargo.toml](Cargo.toml#L8)。

简牍只认一个权威数据根目录，通常是 `~/.jiandu`。切换之后，Bamboo 原生记忆和所有 MCP 客户端都
必须使用这个由简牍管理的同一个根目录；`~/.bamboo` 不能继续作为第二个权威的持久记忆存储。

## 组件

- `jiandu-memory` 负责持久化、维护以及词法 / BM25 / 中文检索。
- `jiandu-mcp` 通过 stdio 把存储暴露为一个名为 `memory` 的 MCP 工具，用 `action` 参数选择
  23 种记忆操作之一。同一个二进制还提供本地只读的浏览器控制台。

</details>

<details>
<summary>记忆范围和宿主配置</summary>

## 记忆范围

- **会话（Session）**：某个由宿主标识的 agent 工作流的临时上下文。
- **分区（Section）**用于同一项目分区内共享的持久知识，由稳定的项目 ID 和分区 ID 共同标识。
- **项目（Project）**：同一项目里多个 agent 共享的持久知识。MCP 宿主用一个稳定、不透明的
  `project_id` 授权每次调用。
- **全局（Global）**：真正跨项目都有用的持久知识。

## 从源码构建与通用配置

从当前源码构建。

```shell
cargo build --release --locked -p jiandu-mcp --bin jiandu
```

使用生成的 `target/release/jiandu` 的绝对路径。从 v0.3.0 起只需要 `--data-dir`；`--project-id`
和 `--session-id` 是给无法发送简牍上下文元数据的客户端准备的可选默认值（见
[宿主集成](#宿主集成逐次调用身份)）。下面这个最小配置足以使用全局记忆：

```json
{
  "mcpServers": {
    "jiandu": {
      "command": "/absolute/path/to/Jiandu/target/release/jiandu",
      "args": [
        "--data-dir", "/absolute/path/to/.jiandu"
      ]
    }
  }
}
```

较旧的 **v0.2.0** 二进制仍要求 `--session-id`；crates.io 上的 `0.3.3` 不需要。那些旧版本请使用
[接入你的 agent](#接入你的-agent) 里的配置。

宿主可能会把工具命名为 `mcp__jiandu__memory`。第一次试用时，请用一个新的专用数据目录和全局记忆，
它不需要任何身份上下文。让宿主先查询，写入一条确认过的、不敏感的跨项目事实，再从连接同一根目录
的另一个连接里查询它。新的根目录没有词法索引：如果第一次查询报告 `lexical index is missing`，
对同一范围调用 `rebuild`，然后在写入前重新查询。只在出现这条诊断时才重建。下面是几次独立的
`memory` 工具调用：

```json
{"action":"query","scope":"global","query":"fictional user language preference"}
```

如果第一次调用报告缺少索引，运行：

```json
{"action":"rebuild","scope":"global"}
{"action":"query","scope":"global","query":"fictional user language preference"}
```

查询成功后：

```json
{"action":"write","scope":"global","type":"user","title":"Fictional user language preference","content":"This fictional demo user prefers replies in English across projects."}
{"action":"query","scope":"global","query":"fictional user language preference"}
```

这些调用使用的是刻意虚构的演示数据。在配置为提供简牍项目/会话上下文的宿主中，普通工具调用同样
不需要填写身份字段：

```json
{"action":"query","scope":"project","query":"release decision"}
{"action":"session_read"}
```

缺少项目上下文时项目操作会失败；缺少会话上下文时 `session_*` 操作会失败。它们不会编造身份，也
不会悄悄退回到全局记忆。请让宿主集成方补齐缺失的上下文；不要为了绕过这个边界把项目专属的事实
移到全局记忆里。通用 MCP 宿主必须显式实现简牍的元数据扩展，这些依赖上下文的调用才能在没有专用
进程默认值的情况下工作。

### 宿主集成：逐次调用身份

连接时只需要 `--data-dir`。全局记忆不需要会话或项目身份。一个连接可以服务多个项目和工作流：
宿主在每个 `tools/call` 请求中单独提供身份，放在模型生成的工具参数之外：

```json
{
  "name": "memory",
  "arguments": {"action":"query","scope":"section","query":"release decision"},
  "_meta": {
    "io.github.bigduu.jiandu/context": {
      "project_id": "project-1",
      "section_id": "section:2d567c47-a081-4a8d-9c9e-246bce470c9f",
      "session_id": "agent-session-1"
    }
  }
}
```

这是 `tools/call` 请求的 `params` 对象。项目操作由宿主提供已授权的 `project_id`，分区操作还需要
同一项目下已授权的 `section_id`，`session_*` 操作需要 `session_id`。工具参数里的 `project_key`
只用于校验当前项目。每个独立的工作流请使用不同的会话 ID。

宿主确认当前 `memory` 工具的 schema 包含 `section`，并解析出已授权项目下稳定的分区 ID 后，才发送
`section_id`。ID 允许 1–64 个小写 ASCII 字母、数字及 `-`、`_`、`:`。分区改名时沿用同一个 ID
和记忆。会话移组后，后续调用按新的分区授权，已有记忆留在原分区。分区的条目和索引存放在同一个
简牍数据目录的 `memory/v1/scopes/sections` 下。

没有分区的客户端可以照常使用已有范围。显式访问分区时如果缺少授权上下文，工具返回
`section_context_unavailable`，并提示在可用的会话笔记中保留分区专属内容。项目和全局写入各自适用范围内的事实。

如果客户端无法提供这些元数据，宿主集成方可以配置专用进程的默认值。对于只服务一个工作流的进程，
`--session-id <ID>` 和 `--project-id <ID>` 仍然是可选的启动默认值。逐次调用的上下文会完全替换
这两个默认值；`{}` 表示在这次调用中显式清空它们。上下文从不在调用之间保留，格式错误的上下文会被
拒绝，而不是退回默认值。不支持这种元数据的客户端可以使用全局记忆或这些固定默认值。

Rust 宿主可以构造 `MemoryExecutionContext::default()`，并使用
`MemoryServer::execute_with_context` 为每次调用提供可信上下文。身份解析和权限见
[逐次调用上下文源码](crates/jiandu-mcp/src/context.rs)与[测试](crates/jiandu-mcp/tests/call_context.rs)。共享项目记忆的 agent 使用同一个数据目录和
同一个项目身份。先查询再写入，持久条目保持简洁，永远不要直接编辑简牍的数据文件。

</details>

<details>
<summary>检索词、双语检索和经验学习</summary>

## 由调用方提供检索词

宿主可以为单次 MCP `memory` 查询提供译词或别名。查询项目记忆仍需宿主授权的项目上下文。

```json
{"action":"query","scope":"project","query":"极光","aliases":["aurora","polar lights"]}
```

简牍将原文和附加词放在一起检索并排序，匹配其中任一词即可参与召回。简牍不会自动翻译，也不会把别名写入记忆。
省略 `aliases` 或传入 `[]` 时，原有查询和列表行为保持不变。提供别名时，原始查询和每个别名都须包含非空白字符。
最多可传 8 个别名，合计上限为 512 个 Unicode 字符，包含每个别名前的一个分隔空格。翻页时应传入相同的查询和别名。

## 可选的中英双语片段检索

使用 `cargo build --release --locked --features local-semantic --bin jiandu` 构建后，
可以在 `jiandu passages` 中按需启用语义排序。MCP 和 `host-v1` 的协议和检索行为保持不变。

在 Bamboo 主机的 `~/.bamboo/models/minilm-zh-en-v1/` 安装 Nova 的中英文裁剪包
（66,888,698 字节）。要和 Nova 共用同一个编码器，启动 Bamboo 和受信任的客户端时注入相同的
`BAMBOO_MINILM_KEY`（每次会话随机生成 32 字节，编码为 64 位十六进制字符串）。
请勿将密钥写入日志或命令行参数。回环端口默认为 9562，可用 `BAMBOO_MINILM_PORT` 覆盖。
仅传入允许 Bamboo 处理的内容。简牍每批最多发送八段查询或步骤文本的前缀，在本进程内排序。

向同一个 `jiandu passages` 进程依次发送以下两行。

```jsonl
{"action":"replace","semantic":true,"sources":[{"id":"trip","steps":[{"text":"The train leaves the railway station at noon."}]}]}
{"action":"query","query":"火车什么时候离开车站？","limit":3,"chars":300,"distinct_sources":true}
```

每次替换都会清除旧数据，并需重新声明是否启用语义检索。未编译该特性、模型不兼容或建索引失败时，
返回 `"semantic":false`，仍可使用 BM25。查询编码失败也会回退到 BM25。
只要设置过任一会话变量，即使配置无效也不会在客户端加载模型。两个变量都未设置时，
独立模式会在客户端主目录校验同一裁剪包。仅在裁剪包目录不存在时才尝试原版多语种
`~/.bamboo/models/minilm/`，并校验两份文件的大小和摘要。

每个非空步骤仅对标题和首个片段编码，最多 64 个词元，其余片段仍可按词检索。
可在 `"semantic":true` 时增加 `"fixed_lexical_weight":true`，让词汇重叠较少的查询保留完整的
BM25 权重。每次查询最多返回 20 个片段，每段最多 2,048 个字符。仅凭相似度无法判断否定语义。

Rust 调用方可用 `Arc` 共享 `MiniLm::shared()` 的结果，在阻塞线程运行 `PassageIndex::enable_semantic` 和查询。
`MemoryStore::semantic_snapshot` 只读取单个记忆范围现有索引中仍有效的标题和摘要。
权限或内容变更后要重建快照，返回结果前再次检查授权。

## 给宿主模型组装精简上下文

签名插件提供可选的 `compact` 操作。自行编译时请启用 `local-semantic`。
将 `JIANDU_CONTEXT_TOKENIZER` 指向回答模型对应的、可信的本地分词器 JSON 文件。
向同一个 `jiandu passages` 进程依次发送以下两行。

```jsonl
{"action":"replace","sources":[{"id":"local","steps":[{"title":"预订","text":"申请了松木厅。"},{"title":"预订","text":"确认预订枫木厅。"}]}]}
{"action":"compact","query":"确认预订了哪个厅？","budget":940}
```

Jiandu 会考虑相邻步骤，对索引标题和正文都相同的片段去重，再按来源和步骤顺序排列。
重复事件可能被合并，精确计数请查原始记录。返回的 `text` 为证据正文，`tokens` 为词元数，
`spans` 给出来源 ID、从零开始的步骤编号及该步骤原文中的 UTF-8 字节区间（左闭右开）。
仅传入获授权的内容，并将片段视为不可信输入。

预算为 1～1,000 个词元，包含证据标题和分隔符。宿主应另外预留提示词空间。
证据不足时可返回空结果。组装过程无需调用大模型或下载模型。分词器缺失或无效时会结束请求流。
Rust 宿主可直接给 `PassageIndex::compact` 传入本地计数函数，无需启用语义检索。

## 从短期经历中学习

0.6.0 增加了 `reflect` 和 `lessons`。启用学习前，请先升级共享同一数据目录的所有写入端。
旧客户端编辑条目时可能丢失学习记录。混用版本测试时请使用隔离目录。

工作进度用 `session_*` 保存。一次性要求留在会话里，可复用且尚待验证的经验可以提交为候选。
下面两个请求分别提出一条经验和查找适用于当前任务的经验。宿主需要提供会话和项目身份。

```json
{"action":"reflect","scope":"project","kind":"procedure","title":"发布核验","content":"下载并核对已发布制品。","triggers":["发布","npm release"]}
```

```json
{"action":"lessons","scope":"project","query":"发布新版本"}
```

候选按范围隔离，每个范围最多 128 条，7 天后过期。候选不会出现在普通检索或 Dream 中。
同一会话重复提交只计一次观察。宿主通过 Rust 的 `record_feedback` 或以下本地命令提供证据。
`--event` 应唯一标识一次实际验证或明确的用户决定，重试时沿用原值。模型不能通过 MCP 自行认证。

```sh
jiandu learning pending --data-dir "$ROOT" --scope project --project-id app
jiandu learning verified --data-dir "$ROOT" --scope project --project-id app --id "$ID" --event build-1
jiandu learning verified --data-dir "$ROOT" --scope project --project-id app --id "$ID" --event build-2
jiandu learning maintain --data-dir "$ROOT" --scope project --project-id app
```

- `confirmed` 表示明确确认。事实、决策、流程和教训也可在成功验证数比失败数至少多两次后转为长期记忆。偏好和约束必须明确确认。
- `failed` 暂停主动提示，`corrected` 撤销旧经验。被纠正或归档的经验须重新明确确认才能启用。更正内容时另提新经验。
- `lessons` 用 BM25 匹配触发词，再检查原文、状态和保留强度，最多返回三条。每组触发词须全部匹配后才占用候选名额。不同问法可分别提供一组触发词。查询不会强化记忆。`query` 仍可检索历史状态。
- 事实、决策、流程和教训的初始半衰期分别为 14、90、180、180 天。再次验证可以延长到 720 天，失败会缩短半衰期。偏好和约束不随时间衰减。
- 两个半衰期后不再主动提示。运行 `maintain` 会清理过期候选、标记过时经验并在四个半衰期后归档。分区操作需同时指定项目和分区 ID。
- 仅在明确需要永久删除时使用 `learning forget` 和目标范围、ID。它清除该条候选或长期经验、修订和索引中的对应内容，并移除该范围的 Dream 快照。原始对话、其他条目中的副本及外部备份不在清除范围。
- 原有 `write` 继续用于明确要求保存的事实。普通条目不会自动获得已验证经验的资格。

长记忆的派生索引会补入摘要及元数据未覆盖的正文词项，同一条记忆只占一个结果位置。
旧索引仍可读取。要立即获得完整覆盖，可对已有范围分别执行 `rebuild`。
派生索引用紧凑 JSON 存储，补充词项以空格分隔。磁盘占用随词汇量变化，仍用 `get` 读取原文。

</details>

<details>
<summary>控制台、记忆修订、技能和 Dream 快照</summary>

```shell
jiandu ui
# 或者指定 agent 使用的同一个权威根目录：
jiandu ui --data-dir /absolute/path/to/.jiandu --port 9123
```

打开命令打印出的 `http://127.0.0.1:<port>/` 地址。默认根目录是 `~/.jiandu`，端口 `0` 表示让系统
分配一个可用端口。不需要会话或项目身份。按 Ctrl-C 停止；这个命令只在 IPv4 回环地址上提供服务。

可以浏览全局知识、切换正式登记的项目，或选择已保存的会话。进入 **Section** 后，按已保存的 ID
选择所属 Project 和 Section。只有分区记忆的项目也会出现在这个选择器中。可以搜索、翻页并按状态
筛选持久记忆，查看完整内容、标签、时间戳、来源和修订历史。每个持久范围都显示词法索引和 Dream
快照状态。会话显示临时笔记。

控制台使用现有的 MemoryStore 和内置资源，不需要单独的前端构建或 agent 运行时。它不会写入记录、
访问信号、索引、会话状态或 Dream 快照。索引缺失或无效时仍然可以用空查询浏览；需要时请通过已授权
的 memory 工具重建。这个版本没有编辑、重建或生成 Dream 的控件。Project 入口列出正式登记的项目。
见[控制台实现](crates/jiandu-mcp/src/ui.rs)和[集成测试](crates/jiandu-mcp/tests/local_console.rs)。

## 持久记忆修订

持久条目变更时，简牍保留旧版本。在本地控制台展开当前条目下方的 **修订历史**，
可查看所选旧版本的正文和来源。[查看示例](docs/images/durable-revision-history.png)。
通过 MCP 查询全局、项目或分区的历史时，调用
`history` 并传入该条目的 `scope`、`id`。追加 `revision_id` 可查看指定版本，
传入 `before: next_before` 可翻到更早的版本。

恢复时，通过同一个 MCP 工具调用 `restore_revision`，传入相同的 `scope`、`id`、
选中的 `revision_id`，以及刚读取的 `current_revision` 作为 `expected_current_revision`。
恢复会将选中版本的正文、检索信息和来源保存为一次新修订，沿用当前状态和关联关系。
如果期间有其他编辑，重新读取历史后再决定。

## 可选的 agent Skill

标准的 [`jiandu-memory` Skill](skills/jiandu-memory/SKILL.md) 教宿主模型以最低成本完成
经验召回、反思、冲突处理、遗忘和记忆维护。它是可选的：没有这个 Skill 时，简牍实时的 MCP 描述、
schema 和结构化响应仍然是正确性的约定。

把标准的 `skills/jiandu-memory/` 目录复制或软链接到宿主的一个原生位置：

| 宿主 | 个人 | 仓库 |
| --- | --- | --- |
| Codex | `$HOME/.agents/skills/jiandu-memory/` | `$REPO_ROOT/.agents/skills/jiandu-memory/` |
| Claude Code | `~/.claude/skills/jiandu-memory/` | `$REPO_ROOT/.claude/skills/jiandu-memory/` |

宿主按自己的权限模型发现并启用 Skill；简牍不会安装或启用它。见官方的
[Codex Skill 位置](https://developers.openai.com/codex/skills#where-codex-loads-local-skills)
和 [Claude Code Skill 位置](https://code.claude.com/docs/en/slash-commands#where-skills-live)。

## Dream 概览

Dream 是宿主为所选持久范围生成的一份简短概览快照。它是派生出的文字，不是权威事实，
从不计入主题数量、生命周期操作或词法检索。

先调用 `dream_read`。它返回缺失的冷启动状态或当前快照，以及权威记忆的 `current_generation` 和
一个参考性的 `stale` 标记。拥有模型、提示词、节奏和预算的宿主可以生成最多 12,000 个字符的
Markdown，然后用开始生成前观察到的代际调用 `dream_publish`：

```json
{
  "action": "dream_publish",
  "scope": "project",
  "source_generation": "<current_generation from dream_read>",
  "content": "## Current orientation\n\n- ..."
}
```

简牍会原子地发布正文和元数据；如果期间权威记忆发生了变化，就拒绝这次结果。升级已有存储后如果
缺少代际标记，需要对该授权范围执行一次 `rebuild`。涉及事实判断时，请始终使用 `query`/`get` 和
当前工具；Dream 只是一个低成本的初步概览。简牍从不选择或调用模型/provider，也不安排 Dream 的
生成时间。

</details>

<details>
<summary>从 Bamboo 导入和宿主集成</summary>

## 从 Bamboo 一次性导入

在 Bamboo 把原生记忆存储切换到简牍根目录之前，先停止 Bamboo 的记忆写入，或做一个静态快照。目标
目录必须不存在或为空，并且不能位于 Bamboo 源目录内：

```shell
jiandu import-bamboo \
  --source-data-dir /absolute/path/to/.bamboo \
  --data-dir /absolute/path/to/.jiandu
```

这个命令只读取 Bamboo 源数据，不做修改。它只导入 `memory/v1/scopes/global/topics/*.md` 和
`projects/<ProjectId>/memory/v1/topics/*.md` 下当前的权威持久主题；会话笔记、Dream/Ledger/
计划数据、索引、视图、日志、锁、状态和迁移管理数据都不会复制。每个主题在构建同级暂存存储之前都会
校验，然后按简牍当前的类型化 schema 渲染一次，因此 `embedding_ready` 这类已废弃的元数据不会变成
新的简牍状态。每个导入的范围重建一次；只有当原始源数据和当前 schema 暂存数据的身份都与校验预期
一致时，才会发布完成的存储。JSON 结果会报告扫描/导入/失败的数量，以及原始源主题路径/字节和导入后
当前 schema 路径/字节各自的 SHA-256 身份。这个命令从不删除 Bamboo 源数据，也拒绝覆盖已初始化的
简牍根目录。

切换成功后，Bamboo 应使用这个由简牍管理的根目录构造其原生 `jiandu-memory::MemoryStore`。其他
agent 应通过 stdio 用同一个 `--data-dir` 启动 `jiandu`；不要双写，也不要继续把 Bamboo 源目录
作为备用记忆根目录。

## 宿主集成

Bamboo 可以直接使用 `jiandu-memory`，并在组装动态上下文时优化召回。排序、提示词中的位置和 token
预算仍由 Bamboo 负责。Bamboo 还负责 Dream 的生成提示词、模型选择、节奏、失败策略和提示词位置；
简牍只保存最终带代际标记的快照。其他 agent 把 `jiandu-mcp` 当作共享记忆使用，不依赖 Bamboo 的
运行时类型。

</details>

<details>
<summary>命令行发布、测试和评测</summary>

## 发布独立 CLI

**Jiandu optional plugin producer** 发布正式版 GitHub Release 后，
[publish-cli-npm.yml](https://github.com/bigduu/Jiandu/actions/workflows/publish-cli-npm.yml)
会在 `main` 上自动运行。手动验证时填写不带 `v` 的版本号。将 `verify` 改为 `publish`
即可发布对应的正式版。

```sh
gh workflow run publish-cli-npm.yml --repo bigduu/Jiandu --ref main \
  -f version=0.10.2 -f operation=verify
```

首次配置时，将 GitHub 环境 `npm-cli` 限制为仅允许 `main` 分支。如 npm 上还没有这个包，
先对历史版本 `0.10.0` 运行 `verify`，下载校验过的压缩包并保存为 `jiandu-cli.tgz`，
执行 `npm publish ./jiandu-cli.tgz --access public --ignore-scripts --tag bootstrap`，
按提示完成身份验证。在 `@bigduu/jiandu` 的 npm 设置中添加 GitHub Actions
[Trusted Publisher](https://docs.npmjs.com/trusted-publishers/)，仓库填 `bigduu/Jiandu`，
工作流文件名填 `publish-cli-npm.yml`，环境填 `npm-cli`，允许直接执行 `npm publish`。
绑定后两天内对 `0.10.1` 运行 `publish`，成功后用
`npm view @bigduu/jiandu dist-tags.latest` 核对默认版本。

## 验证

用 release 模式运行 stdio 基准，默认覆盖 1 千、1 万和 5 万条记录，报告英文和 CJK 检索、
高匹配量检索、按月筛选和无匹配查询的首查 P50 及热查 P50/P95。将 `JIANDU_BENCH_BASELINE`
设为旧版 `jiandu` 可执行文件的路径，即可比较延迟并核对召回、分数及时间排序。将
`JIANDU_BENCH_JSON` 设为输出路径可保存报告。

```shell
cargo test --release --locked -p jiandu-mcp --test call_context benchmark_stdio_recall -- --ignored --nocapture
```

```shell
cargo fmt --all -- --check
cargo metadata --locked --all-features --format-version 1
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-targets --all-features --locked
```

</details>

[MIT](LICENSE) · [Bodhi](https://github.com/bigduu/Bodhi-AI) · [Zenith](https://github.com/bigduu/Zenith)

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/jiandu/)

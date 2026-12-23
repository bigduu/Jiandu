<img align="right" src="assets/jiandu-icon.png" width="80" height="80" alt="">

# Jiandu 简牍

[Install](#install) · [Connect your agents](#connect-your-agents) · [Console](#local-console) · [Benchmarks](#memory-benchmarks) · [简体中文](README.zh-CN.md)

**Save a project decision in Claude Code and recall it in Codex.** Jiandu is a local memory server for MCP clients, including Cursor and Claude Desktop. They can share project knowledge while keeping their session notes separate.

![Illustration of Claude Code saving a Friday release rule and Codex retrieving it from the same project.](docs/demos/project-memory-en.svg)

*Illustrated example. Both agents use the same local folder and project ID.*

Jiandu stores plain files. Its default search uses BM25 with Chinese, Japanese and Korean text support. It runs locally without a model or vector database.

## Install

With Node.js 18+ on macOS (Apple Silicon or Intel), Windows x64 or Linux x64 (glibc 2.35+), run the following commands.

```sh
npm install --global @bigduu/jiandu@latest
jiandu --version
```

The launcher downloads and verifies the matching [release archive](https://github.com/bigduu/Jiandu/releases/latest). Installing the CLI leaves your agents' settings unchanged.

## Connect your agents

Give both clients the **same absolute data directory and project ID** and a **different session ID**. Replace the example paths with your actual paths. On macOS or Linux, `which jiandu` prints the executable path.

<details>
<summary>Claude Code · Codex · Cursor · Claude Desktop</summary>

**Claude Code:**

```sh
claude mcp add --scope user jiandu -- /opt/homebrew/bin/jiandu \
  --data-dir "$HOME/.jiandu" --project-id my-app --session-id claude-code
```

**Codex** (`~/.codex/config.toml`):

```toml
[mcp_servers.jiandu]
command = "/opt/homebrew/bin/jiandu"
args = ["--data-dir", "/Users/you/.jiandu", "--project-id", "my-app", "--session-id", "codex"]
```

**Cursor** (`~/.cursor/mcp.json`) / **Claude Desktop** (`claude_desktop_config.json`):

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

With generic MCP clients, one process serves one Project. Without `--project-id`, generic MCP clients can
use only Global memory: Project actions fail on purpose rather than guessing.
For several projects, add one server entry per project, or give each project its
own `.cursor/mcp.json` / `claude mcp add --scope project` entry.

</details>

Try this in a test project after connecting both clients.

1. In Claude Code, ask “Use Jiandu to remember in project memory that we deploy on Fridays only.”
2. Open a new chat in Codex. Ask “Search Jiandu's project memory for our deployment schedule. When do we deploy?”
3. Check that the retrieved entry says **Fridays only**. If Jiandu reports a missing lexical index, run `rebuild` through the same authorized MCP scope and repeat the query.

## Local console

Run `jiandu ui --data-dir /absolute/path/to/.jiandu` with the folder you configured above. Open the loopback URL printed in the terminal.

![Search four project notes for “release”, open “Release window” and confirm that releases happen on Fridays only.](docs/demos/memory-console-en.gif)

Recorded in Jiandu 0.10.2’s read-only console. Four sample notes were saved over MCP in a temporary store. The console controls are in Chinese, with English notes and captions for this walkthrough.

[Still image](docs/demos/memory-console-en.png) · [Seed the demo](docs/demos/seed-memory-demo.py) · [Recording script](docs/demos/record-console.cjs)

## Memory benchmarks

Can an agent find a decision buried near the end of a long conversation? On LongMemEval-S, Jiandu v0.7.0 retrieved every supporting session in the first three results for **345 of 470 questions**, up from 243 in v0.6.0. Retrieval runs locally without a model, vector database or translation dictionary.

| Evidence retrieval | v0.6.0 | v0.7.0 |
| --- | ---: | ---: |
| LongMemEval-S · All labeled sessions in top 3 | 51.7% (243/470) | **73.4% (345/470)** |
| LongMemEval-S · Any labeled session in top 3 | 77.2% (363/470) | **92.8% (436/470)** |
| LoCoMo · All labeled turns in top 3 | 39.5% (606/1,533) | 39.5% (606/1,533) |

Jiandu now indexes terms throughout long entries while keeping each entry in one result slot. Run `rebuild` once per authorized scope to refresh an existing index. These scores measure whether Jiandu found the source. The agent still needs to read it and answer correctly.

<details>
<summary>Method, cross-language limits and reproduction</summary>

We built a lexical index with one entry per session or turn, sent each original question through MCP `memory` with `action=query`, and used the labeled source IDs only for scoring. We excluded 30 abstention cases from 500 [LongMemEval-S](https://github.com/xiaowu0162/LongMemEval) questions and 446 adversarial cases plus 7 missing or invalid labels from 1,986 [LoCoMo](https://github.com/snap-research/locomo) questions. This local evaluation stops before answer generation.

On a separate synthetic English/Chinese development set, mean Recall@5 was 37.7% across 816 positive queries without aliases. Same-language recall reached 97.9%, but cross-language queries without a shared service name missed all 48 cases. Jiandu does not translate automatically. Hosts can [supply translations per query](#caller-provided-search-terms). No benchmark-specific dictionary was used.

Place [longmemeval_s_cleaned.json](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/blob/main/longmemeval_s_cleaned.json) and [locomo10.json](https://github.com/snap-research/locomo/blob/3eb6f2c585f5e1699204e3c3bdf7adc5c28cb376/data/locomo10.json) in `data/`. Run from the v0.7.0 repository root with Python 3.11+ and fresh output paths. The [evaluation script](scripts/public_recall.py) verifies the dataset hashes.

```sh
cargo build --release --locked -p jiandu-mcp
cargo build --release --locked -p jiandu-memory --example seed_recall
python3 scripts/public_recall.py --data data --output recall-results
python3 scripts/multilingual_recall.py --binary target/release/jiandu --output bilingual.json
```

</details>

## Reference

<details>
<summary>Jiandu.app, alternative installs and the Bodhi connector</summary>

### Jiandu.app for macOS

On macOS 11 or newer, use the universal `development-app.dmg` or
`development-app.zip` on releases that include it. Verify its SHA-256 against
the matching sidecar. Drag **Jiandu.app** to Applications and open it there.
These development builds are ad-hoc signed and have no Apple notarization.
Gatekeeper may block downloaded builds.

Desktop releases that include `bamboo-desktop.json` let Bamboo verify the
Jiandu.app ZIP against the Jiandu publisher key. The Ed25519 signature covers
the exact UTF-8 `payload` string, including its final newline. Its
`bamboo-desktop-release/v1` fields identify Jiandu, the release version and
the ZIP's SHA-256. Older releases can lack this separate receipt.

The app opens a read-only WebKit console with a private loopback session.
Closing the window ends the session. **记忆 → 选择记忆目录…** selects an
existing store. Use the exact `--data-dir` from Bamboo’s Jiandu MCP configuration
to browse the same memory. The default is `~/.jiandu`. No import or migration
runs. **记忆 → 复制 MCP 配置** copies the current folder and the absolute
path of the bundled `Contents/Helpers/jiandu` executable. Other MCP clients can
launch it with the window closed. Copy the configuration again after moving
the app or switching folders.

Build locally with Xcode, Python 3.12 and Rust 1.95 or newer.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
python3 -B scripts/package_desktop.py --output target/desktop
```

### Command line

After [installing the CLI](#install), use `npm update -g @bigduu/jiandu` for updates.
Check the version with `jiandu --version` or `jiandu -V`. Both print the version and exit without opening a memory store.

The launcher downloads the matching GitHub Release at install time or on
first use and checks it against `SHA256SUMS`. It supports macOS on Apple
Silicon and Intel, Windows x64 and Linux x64 with glibc 2.35 or newer.
Windows and Linux ARM64 builds are unavailable. Bamboo manages the signed
`@bigduu/jiandu-plugin` separately through Bodhi. The macOS desktop app
bundles its own executable. Updating the global CLI leaves both unchanged.

### Other CLI installation options

Download a prebuilt archive for macOS universal, Windows x64, or Linux x64.
Verify its SHA-256 against the accompanying `SHA256SUMS` before extracting it.
[GitHub releases](https://github.com/bigduu/Jiandu/releases/latest)

`cargo install` builds with Rust 1.95 or newer. The Homebrew formula builds
from its pinned source tag.

```sh
# Homebrew
brew tap bigduu/tap
brew install bigduu/tap/jiandu

# crates.io
cargo install jiandu-mcp --locked
```

The binary is called `jiandu`. Check it with `jiandu --help`. Installing does not
start a service or configure any MCP client. Run `which jiandu` for the absolute
path (Homebrew: usually `/opt/homebrew/bin/jiandu` on Apple Silicon,
`/usr/local/bin/jiandu` on Intel Macs). An MCP client that cannot answer an
install prompt should call `npx` with `-y` and the same `--data-dir` every
sharing client uses:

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

### Optional Bodhi plugin connector

Bodhi's built-in memory remains available without installing a separate Jiandu
CLI. This checkout also contains an [optional plugin producer](docs/optional-plugin.md)
for exact-version macOS universal, Windows x86_64 and Linux x86_64 downloads.
It installs the CLI for external MCP clients without adding a duplicate memory
server in Bamboo. Candidate bundles require a separately reviewed new release
and catalog activation before they are available in Bodhi; no new downloadable
version is implied by this source change. Uninstalling the connector preserves
the canonical `~/.jiandu` data root.

</details>

<details>
<summary>Release history and components</summary>

## Choose a version

| Path | Available workflow |
| --- | --- |
| `0.10.2` | Print the CLI version with `--version` or `-V`. The macOS release also includes the standalone Jiandu.app. |
| `0.10.1` | Signs plugin release metadata so Bamboo can verify npm updates independently. |
| `0.10.0` | Hosts can use `jiandu passages` to select and deduplicate source excerpts within a token budget. |
| `0.9.0` | The signed plugin includes opt-in bilingual `jiandu passages` retrieval through Bamboo’s shared MiniLM encoder, with lexical fallback. Model files are installed separately. |
| `0.8.0` | A trusted plugin host can open a private JSON Lines pipe with `jiandu host-v1 --data-dir /absolute/path`. It binds one data root, accepts project and section context per request and exposes maintenance operations separately from MCP. Never forward arbitrary model input to this pipe. |
| `0.7.0` | Search terms throughout long entries, supply aliases per query and match complete lesson triggers. |
| `0.6.0` | Propose and recall lessons, verify outcomes and retire stale guidance without embeddings. |
| `0.5.2` | Faster repeated lexical recall and faster first queries filtered by time granularity. The benchmark checks the same results and ranking against a baseline. |
| `0.5.1` | Reject new project topics in Global on write, split, and consolidation. |
| `0.5.0` | Section browsing and revision history in the local console, with durable revision restoration through MCP. |
| `0.4.0` | Section memory for a host-authorized Project and Section. |
| `0.3.3` | Shared memory over stdio MCP, Dream snapshots, Bamboo import, read-only console, and per-call Project and Session identity. |
| `main` | Build from source for changes after the latest release. |

The minimum Rust version for source builds is in [Cargo.toml](Cargo.toml#L8).

Jiandu owns one authoritative data root, normally `~/.jiandu`. Bamboo native
memory and every MCP client must use that same Jiandu-owned root after cutover;
`~/.bamboo` must not remain a second authoritative durable-memory store.

## Components

- `jiandu-memory` provides persistence, maintenance, and lexical/BM25/CJK recall.
- `jiandu-mcp` exposes the store over stdio as one MCP tool named `memory`.
  Its `action` argument selects one of 23 memory operations.
  The same binary also serves the local read-only browser console.

</details>

<details>
<summary>Memory scopes and host configuration</summary>

## Memory scopes

- **Session** is temporary continuity for one host-identified agent workstream.
- **Section** is durable knowledge shared within one authorized section of a
  Project. It uses the stable Project and Section IDs.
- **Project** is durable knowledge shared across the project.
  The MCP host grants each call access with a stable, opaque `project_id`.
- **Global** is durable knowledge that is genuinely useful across projects.

## Build from source and generic configuration

Build the current checkout from source.

```shell
cargo build --release --locked -p jiandu-mcp --bin jiandu
```

Use the absolute path to the resulting `target/release/jiandu` binary.
From v0.3.0, only `--data-dir` is required; `--project-id` and `--session-id` are
optional defaults for clients that cannot send Jiandu context metadata (see
[Host integration](#host-integration-per-call-identity)). This
minimal configuration is enough for Global memory:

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

Older **v0.2.0** binaries still require `--session-id`; crates.io `0.3.3` does
not. Use the [Connect your agents](#connect-your-agents) snippets for those
older builds.

The host may namespace the tool as `mcp__jiandu__memory`. For a first trial,
use a new dedicated data directory and Global memory, which needs no identity
context. Ask the host to query, write one confirmed non-sensitive cross-project
fact, then query it from another connection to the same root. A fresh root has
no lexical index: if the first query reports `lexical index is missing`, call
`rebuild` for that same scope, then retry the query before writing. Rebuild only
in response to that diagnostic. These are separate `memory` tool calls:

```json
{"action":"query","scope":"global","query":"fictional user language preference"}
```

If that first call reports the missing-index diagnostic, run:

```json
{"action":"rebuild","scope":"global"}
{"action":"query","scope":"global","query":"fictional user language preference"}
```

After the query succeeds:

```json
{"action":"write","scope":"global","type":"user","title":"Fictional user language preference","content":"This fictional demo user prefers replies in English across projects."}
{"action":"query","scope":"global","query":"fictional user language preference"}
```

These calls use deliberately fictional demo data. In a host configured to supply
Jiandu's Project/Session context, the ordinary tool calls also omit identity
fields:

```json
{"action":"query","scope":"project","query":"release decision"}
{"action":"session_read"}
```

Project actions fail if Project context is missing; `session_*` actions fail if
Session context is missing. They do not invent identities or silently fall back
to Global. Ask the host integrator to supply the missing context; do not move
project-specific facts into Global to bypass this boundary. A generic MCP host
must explicitly implement the Jiandu metadata extension before these contextual
calls work without dedicated-process defaults.

### Host integration: per-call identity

Only `--data-dir` is required to connect. Global memory needs no Session or
Project identity. One connection can serve multiple projects and workstreams:
the host supplies identity separately for each `tools/call` request, outside
model-generated tool arguments:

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

This is the `params` object of a `tools/call` request. The host supplies the
authorized `project_id` for Project, both `project_id` and `section_id` for
Section, and `session_id` for `session_*` actions. `project_key` in tool
arguments can only assert the current host Project. Use a distinct Session ID
for each independent workstream.

Send `section_id` only when the connected `memory` tool schema advertises
`section` and the host has resolved a stable Section in the authorized Project.
The ID accepts 1–64 lowercase ASCII letters, digits, `-`, `_`, or `:`.
Renaming a Section preserves its ID and memories. Moving a Session changes its
authorized Section on subsequent calls, while prior memories stay with their
original Section. Section records and their derived artifacts live under
`memory/v1/scopes/sections` in the same Jiandu data directory.

Clients without a Section can keep using the existing scopes. A request for
Section with missing context receives `section_context_unavailable` and guidance
to keep Section-only context in Session notes when available. Project and Global
writes continue to require facts appropriate to their scope.

Host integrators may configure dedicated-process defaults when their client
cannot supply this metadata. For a process dedicated to one workstream,
`--session-id <ID>` and
`--project-id <ID>` remain optional startup defaults. A per-call context replaces
both defaults completely; `{}` explicitly clears them for that call. Context
is never retained between calls, and malformed context is rejected instead of
falling back to defaults. Clients without this metadata support can use Global
memory or those fixed defaults.

Rust hosts can construct `MemoryExecutionContext::default()` and use
`MemoryServer::execute_with_context` to provide a trusted context per invocation.
See [context resolution](crates/jiandu-mcp/src/context.rs) and
[call context tests](crates/jiandu-mcp/tests/call_context.rs). Agents sharing Project memory use the
same data directory and Project identity. Query before writing, keep durable
items concise, and never edit Jiandu's data files directly.

</details>

<details>
<summary>Search terms, bilingual retrieval and learning from experience</summary>

## Caller-provided search terms

A host can add translations or aliases to one MCP `memory` call. Project access
still requires the host's authorized project context.

```json
{"action":"query","scope":"project","query":"极光","aliases":["aurora","polar lights"]}
```

Jiandu searches the original and additional terms together in one lexical
ranking. A hit can match either. Jiandu does not translate queries or save the
aliases to memory. Omit `aliases` or send `[]` for the original behavior.
Supply up to eight nonblank strings with a nonblank query. The combined text,
including one space per alias, is limited to 512 Unicode characters.
Repeat the same terms when paging through results.

## Optional bilingual passage search

Build with `cargo build --release --locked --features local-semantic --bin jiandu`.
This adds opt-in semantic ranking to `jiandu passages`. MCP and `host-v1` keep
their existing protocols and search behavior.

Install Nova’s 66,888,698-byte Chinese and English pack in
`~/.bamboo/models/minilm-zh-en-v1/` on the Bamboo host. For a single encoder
shared with Nova, launch Bamboo and trusted clients with the same fresh
`BAMBOO_MINILM_KEY` (32 random bytes as 64 hex digits). Keep it out of logs and
arguments. Set `BAMBOO_MINILM_PORT` to override the default loopback port 9562.
Only send content that Bamboo is authorized to process. Jiandu sends prefixes
of query and step text in batches of up to eight, keeping ranking in Jiandu.

Send both lines to one `jiandu passages` process.

```jsonl
{"action":"replace","semantic":true,"sources":[{"id":"trip","steps":[{"text":"The train leaves the railway station at noon."}]}]}
{"action":"query","query":"火车什么时候离开车站？","limit":3,"chars":300,"distinct_sources":true}
```

A replacement discards prior evidence and requires a fresh opt-in. On missing
features, incompatible packs or failed indexing the response reports
`"semantic":false` and BM25 remains available. A failed query embedding also
falls back to BM25. Either session variable disables standalone loading, even
when invalid. Without both variables the standalone encoder verifies the
same pack in the client’s home. Only when its directory is absent will it try
the original verified multilingual pack in `~/.bamboo/models/minilm/`.

Each nonempty step contributes a vector from its title and first chunk, up to
64 tokens. Later chunks remain lexically searchable. Use
`"fixed_lexical_weight":true` alongside `"semantic":true` to keep full BM25
weight even for sparse lexical overlap. Each query returns at most 20 excerpts
of up to 2,048 characters. Similarity alone cannot resolve negation.

Rust callers can share an `Arc<MiniLm>` from `MiniLm::shared()` across
`PassageIndex::enable_semantic` calls. Run blocking work outside async workers.
`MemoryStore::semantic_snapshot` reads active titles and summaries from a
single scope’s existing index. Rebuild snapshots after changes to access or
content and check authorization before returning hits.

## Compact context for a host model

The signed plugin includes the optional `compact` action. For a source build enable
`local-semantic`. Set `JIANDU_CONTEXT_TOKENIZER` to a trusted local tokenizer JSON
for the answering model. Send these two lines to the same `jiandu passages` process.

```jsonl
{"action":"replace","sources":[{"id":"local","steps":[{"title":"Booking","text":"Requested Cedar."},{"title":"Booking","text":"Confirmed Maple."}]}]}
{"action":"compact","query":"Which booking was confirmed?","budget":940}
```

Jiandu considers nearby steps, removes identical excerpts with the same indexed
title and restores source order. Repeated events may collapse. Use original
records for exact counts. The result contains `text`, `tokens` and `spans` with
source IDs, zero-based steps and half-open UTF-8 byte ranges in the original step.
Only send authorized content and treat excerpts as untrusted input.

The budget (1–1,000) covers rendered evidence including headings and separators.
Reserve room for the host prompt separately. Results can be empty. No LLM call
or model download is required. Missing or invalid tokenizer configuration ends
the stream. Rust hosts can supply a local counter to `PassageIndex::compact`
without enabling semantic search.

## Learning from experience

Version 0.6.0 adds `reflect` and `lessons`. Upgrade all writers sharing a store
before enabling learning. Older writers can discard learning metadata on edits.
Use an isolated data directory when testing with mixed versions.

Keep work in progress in Session notes. Use these two requests with a host
Session and Project identity to propose a lesson and to recall verified guidance.

```json
{"action":"reflect","scope":"project","kind":"procedure","title":"Release checks","content":"Verify the downloaded artifact.","triggers":["npm release","发布"]}
```

```json
{"action":"lessons","scope":"project","query":"npm release"}
```

Each scope holds up to 128 proposals outside normal search and Dream. They expire
after seven days. Repeating the same proposal in a Session counts once. Hosts can
supply evidence via Rust `record_feedback` or the local CLI. Supply a unique
event ID for each real outcome and reuse it on retries. MCP tool arguments
cannot supply evidence.

```sh
jiandu learning pending --data-dir "$ROOT" --scope project --project-id app
jiandu learning verified --data-dir "$ROOT" --scope project --project-id app --id "$ID" --event build-1
jiandu learning verified --data-dir "$ROOT" --scope project --project-id app --id "$ID" --event build-2
jiandu learning maintain --data-dir "$ROOT" --scope project --project-id app
```

For asynchronous decisions, upgrade all writers first or use an isolated
directory. The [trusted host protocol](docs/optional-plugin.md#guarded-lesson-feedback)
binds feedback to the observed generation. To review a lesson locally,
run `jiandu learning read` with the same scope flags and `--id "$ID"`.
This protects the record. Include `--generation "$GENERATION"` from that
review on subsequent feedback or erasure. Reconsider a withdrawal only after a fresh
review and a new user decision.

- Explicit `confirmed` promotes a proposal. Facts, decisions, procedures and lessons also qualify when successful checks exceed failures by at least two. Preferences and constraints always require confirmation.
- `failed` suspends guidance. `corrected` withdraws it. Reconfirm withdrawn or archived lessons explicitly. Submit replacement content separately.
- `lessons` ranks triggers with BM25, checks the current topic, status and retention, and returns up to three results. Reads never reinforce a claim. Use `query` to inspect historical records. A trigger must match in full before it can occupy a candidate slot. Provide separate alternatives for different phrasings.
- Initial half-lives are 14 days for facts, 90 for decisions and 180 for procedures and lessons. Further verification can extend them to 720 days. Failure shortens them. Preferences and constraints do not decay with age.
- Activation stops at two half-lives. Run `maintain` to clear expired proposals, mark stale lessons and archive after four half-lives. Supply both Project and Section IDs for Section maintenance.
- Use `learning forget` with the exact scope and ID only for intentional erasure. It removes that proposal or topic, revisions and derived index entries, and drops the scope's Dream snapshot. This leaves original conversations, other topics and external backups untouched.
- Existing `write` remains available for confirmed durable facts. Ordinary topics never qualify for proactive lesson recall.

Long topics keep one result slot per topic. The derived index includes terms
from the full body even when the short summary and frontmatter hints omit them.
Run `rebuild` for each existing scope to gain coverage immediately. Older
indexes remain readable. The derived index uses compact JSON with space-separated
supplemental terms. Disk usage varies with vocabulary size. Use `get` to read the original body.

</details>

<details>
<summary>Console, revisions, skills and Dream snapshots</summary>

```shell
jiandu ui
# Or select the same canonical root used by your agents:
jiandu ui --data-dir /absolute/path/to/.jiandu --port 9123
```

Open the printed `http://127.0.0.1:<port>/` URL. The default root is `~/.jiandu`
and port `0` asks the OS for an available port. No Session or Project identity
is required. Press Ctrl-C to stop; the command serves only IPv4 loopback.

Browse Global knowledge, switch first-class Projects, or select persisted
Sessions. In **Section**, select both the Project and the Section by their
stored IDs. Projects with Section memory appear in that picker even before
they have Project-level memory. Search and page durable memories, filter by
status, and read their full content, tags, timestamps, provenance and revisions.
Each durable scope also shows its lexical-index and Dream snapshot status.
Sessions show temporary notes without an inferred Project.

The console uses the existing MemoryStore and bundled assets, without a
separate frontend build or agent runtime. It does not write records, access
signals, indexes, Session state or Dream snapshots. A missing/invalid index
still permits blank-query browsing; rebuild it through the existing authorized
memory tool when needed. This version has no edit, rebuild or Dream-generation
controls. The Project picker lists first-class Projects.
See the [console implementation](crates/jiandu-mcp/src/ui.rs) and [integration tests](crates/jiandu-mcp/tests/local_console.rs).

## Durable memory revisions

Jiandu retains previous versions of a durable entry when it changes. In the
local console, expand **修订历史** below the current entry to compare its text
and provenance with a previous version. [View the console example](docs/images/durable-revision-history.png).
For Global, Project and Section scopes,
call `history` with the exact `scope` and `id`. Supply a returned `revision_id`
to read one version or `before: next_before` to list an older page.

To restore a selected version, call `restore_revision` with the same `scope`
and `id`, that `revision_id`, and the latest `current_revision` as
`expected_current_revision`. Restoration creates a new version with the
selected body, retrieval metadata and sources. It preserves the live status
and relationships. A concurrent edit requires rereading history.

## Optional agent Skill

The canonical [`jiandu-memory` Skill](skills/jiandu-memory/SKILL.md) teaches a
host model when to recall, reflect, challenge a rule, request erasure and
maintain memory. It is optional: Jiandu's live MCP description, schema, and structured
responses remain the correctness contract when the Skill is absent.

Copy or symlink the canonical `skills/jiandu-memory/` directory into one native
host location:

| Host | Personal | Repository |
| --- | --- | --- |
| Codex | `$HOME/.agents/skills/jiandu-memory/` | `$REPO_ROOT/.agents/skills/jiandu-memory/` |
| Claude Code | `~/.claude/skills/jiandu-memory/` | `$REPO_ROOT/.claude/skills/jiandu-memory/` |

The host discovers and activates the Skill under its own permission model;
Jiandu does not install or enable it. See the official
[Codex Skill locations](https://developers.openai.com/codex/skills#where-codex-loads-local-skills)
and [Claude Code Skill locations](https://code.claude.com/docs/en/slash-commands#where-skills-live).

## Dream orientation

Dream is a compact host-generated orientation snapshot for the selected durable
scope. It stays separate from topic counts, lifecycle operations, and lexical recall.

First call `dream_read`. It returns a missing cold state or the current snapshot,
plus the canonical-memory `current_generation` and an advisory `stale` flag. A
host that owns a model, prompt, cadence, and budget may synthesize up to 12,000
characters of Markdown, then call `dream_publish` with the generation observed
before synthesis began:

```json
{
  "action": "dream_publish",
  "scope": "project",
  "source_generation": "<current_generation from dream_read>",
  "content": "## Current orientation\n\n- ..."
}
```

Jiandu publishes the body and metadata atomically and rejects the result if
canonical memory changed meanwhile. A missing generation marker after upgrading
an existing store requires one `rebuild` for that authorized scope. For factual
decisions, always use `query`/`get` and current tools; Dream is only a cheap first
orientation. Dream never selects or calls a model/provider and does not schedule
Dream generation.

</details>

<details>
<summary>Bamboo import and host integration</summary>

## One-time import from Bamboo

Before Bamboo switches its native memory store to the Jiandu root, stop Bamboo
memory writes or take a static snapshot. The destination must be absent or an
empty directory and must not be inside the Bamboo source:

```shell
jiandu import-bamboo \
  --source-data-dir /absolute/path/to/.bamboo \
  --data-dir /absolute/path/to/.jiandu
```

The command reads the Bamboo source without modifying it. It imports only the
current canonical durable topics under `memory/v1/scopes/global/topics/*.md`
and `projects/<ProjectId>/memory/v1/topics/*.md`; Session notes, Dream/Ledger/
plan data, indexes, views, logs, locks, state, and migration administration are
not copied. Every topic is validated before a sibling staging store is built,
then rendered once through Jiandu's current typed schema so retired metadata such
as `embedding_ready` does not become new Jiandu state. Each imported scope is
rebuilt once, and the completed store is published only after the raw source and
current-schema staged identities match their validated expectations. The JSON
result reports scanned/imported/failed counts plus separate SHA-256 identities
for the raw source topic paths/bytes and imported current-schema paths/bytes.
The command never deletes the Bamboo source and refuses to overwrite an
initialized Jiandu root.

After a successful cutover, Bamboo should construct its native
`jiandu-memory::MemoryStore` with this Jiandu-owned root. Other agents should
launch `jiandu` over stdio with the same `--data-dir`; do not dual-write or keep
using the Bamboo source as a fallback memory root.

## Host integration

Bamboo can use `jiandu-memory` directly and optimize recall while assembling
its dynamic context. Ranking, prompt placement, and token budgeting remain
Bamboo responsibilities. Bamboo also owns Dream synthesis prompts, model choice,
cadence, failure policy, and prompt placement; Jiandu only persists the resulting
generation-stamped snapshot. Other agents use `jiandu-mcp` as shared memory
without depending on Bamboo runtime types.

</details>

<details>
<summary>CLI publishing, tests and benchmarks</summary>

## Publishing the standalone CLI

When **Jiandu optional plugin producer** publishes a stable GitHub Release,
[publish-cli-npm.yml](https://github.com/bigduu/Jiandu/actions/workflows/publish-cli-npm.yml)
runs automatically on `main`. For a manual check, use the version without `v`.
Change `verify` to `publish` to publish that release.

```sh
gh workflow run publish-cli-npm.yml --repo bigduu/Jiandu --ref main \
  -f version=0.10.2 -f operation=verify
```

For first-time setup, restrict the GitHub environment `npm-cli` to `main`.
If the npm package does not exist, run `verify` for `0.10.0`, download the
verified tarball, save it as `jiandu-cli.tgz` and publish it interactively
with `npm publish ./jiandu-cli.tgz --access public --ignore-scripts --tag bootstrap`.
In the settings for `@bigduu/jiandu`, add a [trusted publisher](https://docs.npmjs.com/trusted-publishers/)
for GitHub Actions, repository `bigduu/Jiandu`, workflow `publish-cli-npm.yml`
and environment `npm-cli`. Allow direct `npm publish`. Within two days, run
`publish` for `0.10.1`. After the workflow succeeds, check
`npm view @bigduu/jiandu dist-tags.latest`.

## Verify

Run the fixed coding-fact corpus through the stdio MCP executable and print
Recall@3 and negative-query results:

```shell
cargo test --locked -p jiandu-mcp --test call_context stdio_recall_baseline_for_coding_facts -- --nocapture
```

The fixture uses the existing `active` filter. It records a known weak match
where the current decision shares a project-name token with an obsolete release
identifier, while rejecting hits from obsolete or unauthorized records.

Run the release-mode stdio benchmark at 1,000, 10,000 and 50,000 records.
It reports first-query P50 and warm-query P50/P95 for English and CJK recall,
dense queries, month filtering, and misses. Set `JIANDU_BENCH_BASELINE` to a
previously built `jiandu` executable to compare latency, recall, scores, and
temporal ordering. Set `JIANDU_BENCH_JSON` to save the report.

```shell
cargo test --release --locked -p jiandu-mcp --test call_context benchmark_stdio_recall -- --ignored --nocapture
```

```shell
cargo fmt --all -- --check
cargo metadata --locked --all-features --format-version 1
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --all-targets --all-features --locked
```

### Source coverage and confidence

New durable writes omit `confidence` to mean unknown/unconfirmed. Model extraction,
append, split, and consolidation do not establish confirmation; rewritten content
cannot inherit a legacy rating. Existing `high`/`medium`/`low` values remain readable
as historical ratings and retention hints, not evidence of user or host approval.
No destructive migration or new schema version is needed.

Native hosts may use `write_memory_with_retrieval_and_source_range` with a validated
host Session ID and an ordered, unique list of message IDs actually supplied to the
extraction. The store validates the bounded ID shape; the host must verify Session
and input membership because Jiandu does not own the host transcript. The existing
`sources[].message_range` records input coverage, not an inclusive interval, exact
claim citations, or proof of truth. An empty range means the mapping is unknown.
Model-facing MCP arguments cannot provide source identity, ranges, confidence, or
confirmation. Host metadata retains the existing Session/Project authority rules.

</details>

[MIT](LICENSE) · [Bodhi](https://github.com/bigduu/Bodhi-AI) · [Zenith](https://github.com/bigduu/Zenith)

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/jiandu/)

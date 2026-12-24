# Jiandu plugin

Bamboo hosts using the plugin protocol require Jiandu 0.8.0 or newer.
Upgrade **all writers** before enabling guarded learning in a shared data directory.
Older binaries may discard generation metadata or write feedback without checking it.
Use a separate data root if any writer cannot upgrade.
The signed executable supports trusted hosts through the private command
`jiandu host-v1 --data-dir /absolute/path`, external MCP clients through
the default command and the read-only console through `ui`. Never forward
model requests directly to host-v1. It includes maintenance and feedback
operations reserved for the host. Empty `provides` prevents duplicate MCP
registration. Installation alone does not start a service or migrate data.

Starting with 0.9.0, the signed binary also supports the opt-in
[`passages` command](https://github.com/bigduu/Jiandu/blob/v0.9.0/README.md#optional-bilingual-passage-search).
It includes `local-semantic` support without model weights. Configure Bamboo
and the trusted client with the same fresh `BAMBOO_MINILM_KEY` to use one
resident encoder. Configured sessions fall back to lexical retrieval if the
service is incompatible. The `host-v1` and MCP protocols stay unchanged.

This repository supplies the producer. Candidate artifacts are not a published
release or an active plugin-center entry. A maintainer must publish a new,
immutable version and accept the generated bundle URL/checksum in Bodhi's
catalog before users can download that version from the plugin center.
Workflow candidates and publication require a provisioned signing key, verified
Ed25519 sidecars and separate acceptance of Jiandu's reviewed public key in the
consumer. A bundle checksum alone does not satisfy that trust policy.

## Guarded lesson feedback

The trusted host probes `learning_capabilities` with `[]` on each new pipe.
Require `ok.feedback_generation == 1` before relying on guarded feedback.
Ignore additional capability fields.
An unsupported operation means this host cannot provide the guarantee.
Disable asynchronous feedback for that pipe. Never replay a guarded operation
through the legacy method.

| host-v1 method | Positional arguments | Result under `ok` |
| --- | --- | --- |
| `reflect_guarded` | scope, session, experience | Proposal with an opaque `generation` |
| `recall_lessons_guarded` | scope, query | Lessons with their own `generation` |
| `read_lesson` | scope, id | Current proposal or topic, status and `generation` |
| `record_feedback_guarded` | scope, id, generation, event ID, outcome | Reflection after the decision |
| `update_lesson_aliases` | scope, id, generation, triggers | Reflection with the revised retrieval terms |

Keep project and section in the request envelope. Save the generation at
observation time, together with the exact scope and lesson ID. A retry must
send the original arguments unchanged. A stale generation or an unguarded
write to a protected lesson returns `InvalidInput`. Missing or expired
proposals return `NotFound`. A repeated transition can acknowledge its
original event without issuing a fresh token.

The first guarded observation or read protects a legacy record in place.
Legacy recall remains read-only. To reconsider withdrawn guidance, show the
result of a new `read_lesson` to the user and send a fresh explicit
`confirmed` decision against that generation. Never refresh a rejected
decision in the background. Keep all evidence and feedback operations out of
model arguments.

An alias edit preserves the decision and evidence. To replace advice, first
withdraw the old lesson with `corrected`, then propose the revised body
separately. If the proposal fails, the old advice stays withdrawn. An unrelated
proposal never implicitly withdraws another lesson. Erasure and expiry
discard the old generation even if the same claim is proposed again.

## Lesson preview

Require `ok.lesson_applicability == 1` for both preview methods. Only a trusted
host can attach examples to a confirmed, active, guarded lesson. Use the
observed project or section scope, ID and generation. Keep examples and
preview results out of model requests. Preview never activates advice.

| host-v1 method | Positional arguments | Result under `ok` |
| --- | --- | --- |
| `set_lesson_examples` | scope, id, generation, examples | `true` |
| `preview_lesson` | scope, id, generation, query | `applicable`, `excluded` or `unknown` |

For example, pair an import problem with a typography exception.

```json
{"positive":[["import","missing"],["导入","缺少"]],"negative":[["font"],["字号"]]}
```

Each side requires 1 to 12 examples. Each example requires 1 to 8 literal
terms of 1 to 96 characters each. Omit control characters and surrounding
whitespace. Queries can contain up to 512 characters. Oversized inputs fail.

All terms in one example must match, in any order. ASCII letters ignore case.
ASCII letters, digits and underscores form words. Chinese terms match substrings.
Any matching negative example wins. Without a pair or a positive match, the
result is `unknown`. Treat errors as unavailable and never apply a preview.

The first write fixes the pair for that generation. Retry with identical
examples. Jiandu stores one pair per lesson in local scope state, outside
the topic and indexes. A new generation ignores the old pair. Assigning a
new pair replaces the old one. Forgetting the lesson removes the pair.
Jiandu does not store preview queries.

## Lesson validation

Require `ok.lesson_validation == 1` on the current host-v1 pipe. Both methods
require an active, explicitly confirmed project or section lesson with
examples assigned to the current generation. Only trusted hosts can call
these methods. On any error or missing capability, withhold the Skill preview.

| host-v1 method | Positional arguments | Result under `ok` |
| --- | --- | --- |
| `lesson_validation` | scope, id, generation | Current grade |
| `record_lesson_check` | scope, id, generation, check | Grade after this check |

The host selects independent cases, runs trusted checks and supplies the
verdict. Never accept a verdict or command from the model. Hash the stable
case input with SHA-256. Exclude the run ID, kind and verdict from the input.
Send the digest as 64 lowercase hex digits.

```json
{"case_id":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","kind":"positive","passed":true}
```

A `positive` check requires correct output with the lesson applied. A
`negative` check requires correct output without applying it. A `regression`
check must reproduce the original defect, verify the fix and preserve the
controls. A case can count in only one category. Replays add no evidence.

```json
{"tier":"skill_ready","positive":2,"negative":2,"regression":1}
```

The grade starts at `candidate`. One pass of each kind earns `verified`.
Two positive passes, two negative passes and one regression pass earn
`skill_ready`. Read the current grade again before previewing a Skill.
Validation never installs a Skill or changes ordinary lesson recall.

Jiandu stores up to 256 distinct passing digests and their kinds with the
private examples. It rejects further distinct passes. Any failure, even
at capacity, removes the matching pass and freezes the grade at `blocked`.
Alias edits and example retries preserve the grade. A new generation
requires new examples and checks. Forgetting the lesson removes both.

## Scoped Skill rollouts

Require `ok.skill_rollout == 1` on the current host-v1 pipe. Keep rollout
policy and authorization in the trusted host. A lane names one procedure
family within a project or section. Use 1 to 64 lowercase ASCII letters,
digits, hyphens or underscores. Never use a query or session ID as a lane.

| host-v1 method | Positional arguments | Result under `ok` |
| --- | --- | --- |
| `skill_rollout` | scope, lane | Effective assignment |
| `set_skill_rollout` | scope, lane, expected revision, stable, trial, percent | Saved assignment |

A new lane returns the following assignment.

```json
{"revision":null,"stable":null,"trial":null,"percent":0}
```

Send the revision you read, including `null` for a new lane. Jiandu rejects
stale writes. A change issues a new opaque revision. An identical write
with the current revision keeps it. Disable a lane with two null references
and zero percent. Disabled lanes retain their revision. Each scope holds
up to 128 lanes, including disabled lanes.

For each version, send exactly `{"id":"…","generation":"…"}` from the
authorized decision. Each reference must identify an active, explicitly
confirmed `procedure` with current examples and a `skill_ready` grade.
A trial requires a stable version with a different ID and an integer
percentage of 1 to 100. Without a trial, send zero. Promote a trial by
assigning it as stable with a fresh host decision.

Every read checks the current evidence. A `blocked` trial returns only
the eligible stable version and zero percent. An ineligible stable version
or any other loss of trial eligibility withholds both versions. The revision
tracks the saved assignment, so compare the whole response before using
a preview. Forgetting either lesson clears both references and changes
the revision in every affected lane.

Check current user intent and applicability before previewing the selected
version. On veto, uncertainty, an error or a missing capability, withhold
the preview. Jiandu never installs a Skill or sends rollout traffic itself.

## Installed executable and shared data

The Bamboo installer places the executable at an absolute package-owned path:

| Host | Executable relative to the installed `jiandu` plugin directory |
| --- | --- |
| macOS, Apple Silicon or Intel | `bin/macos/jiandu` (universal Mach-O) |
| Windows x86_64 | `bin/windows/jiandu.exe` |
| Linux x86_64, glibc 2.35 or newer | `bin/linux/jiandu` |

For the default Bamboo data directory, an example macOS path is
`/Users/you/.bamboo/plugins/jiandu/bin/macos/jiandu`. Derive the **actual absolute
installed path** from the host's configured Bamboo data directory, followed by
`plugins/jiandu/` and the platform suffix above; a custom data directory changes
it. The current host API/CLI need not expose `plugin_dir`. A copyable executable
path in Bodhi is part of the separate [consumer activation work in Zenith #375](https://github.com/bigduu/Zenith/issues/375).
Do not rely on `PATH`, Homebrew, a Rust compiler, or shell expansion of `~`.

Configure an external client, for example with a generic MCP JSON configuration:

```json
{
  "mcpServers": {
    "jiandu": {
      "command": "/Users/you/.bamboo/plugins/jiandu/bin/macos/jiandu",
      "args": ["--data-dir", "/Users/you/.jiandu"]
    }
  }
}
```

Replace both paths with the user's actual paths. On Windows JSON must escape
backslashes, for example `C:\\Users\\you\\.jiandu`, or use forward slashes.
Every client and the plugin host must use the same canonical
Jiandu-owned data root, normally `~/.jiandu`. Installation and removal touch
only package-owned artifacts; removal preserves this root. Close external
clients before removing/upgrading the executable they use. Their configurations
remain under the user's control and will need updating after removal.

The [Jiandu memory Skill](../skills/jiandu-memory/SKILL.md) describes when to
propose, verify or retire a lesson. The host must supply a Session for
`reflect`, even in Global scope. Read applicable rules with `lessons`.
Only the host or operator can attest outcomes. Upgrade all writers before
learning in a shared store because an older writer can discard learning metadata.

Global reads need no identity. Project and Session operations require the
trusted host to provide `_meta["io.github.bigduu.jiandu/context"]` on each
`tools/call`; sharing a data directory does not grant Project authority.
For a dedicated process whose host cannot send this metadata, the host can
explicitly configure optional `--project-id` and `--session-id` defaults.
Never ask the model to invent an identity or move Project facts to Global to
bypass missing authority. See the [host context implementation](../crates/jiandu-mcp/src/context.rs).
Stdio MCP is the CLI's default mode: use `--data-dir` directly, without a `mcp`
subcommand. The copyable baseline configuration grants no Project or Session
identity. A host must derive the data root from its active memory configuration,
so an explicitly configured root is shared rather than guessed again.

The installed CLI can also run a local read-only console:

```shell
/absolute/installed/path/jiandu ui --data-dir /absolute/path/to/.jiandu
```

## Producer contract

`plugin-release.yml` is manually dispatched from merged `main` only. By default
it uploads signed candidate workflow artifacts without creating a release. It
builds the current Cargo workspace version without
changing crate manifests. The producer accepts only stable `X.Y.Z` versions;
prerelease and build suffixes are rejected before packaging so an RC cannot be
published through this stable release path or selected as Latest. It builds
macOS arm64 + x86_64 combined by `lipo`, Windows
x86_64 MSVC, and Linux x86_64 GNU on Ubuntu 22.04. Linux requires glibc 2.35+;
Windows ARM and Linux ARM are outside this release matrix. macOS is built with
an 11.0 deployment target. Each runner executes CLI help and a real stdio MCP
handshake against a new temporary root, checks the exact server version and
single `memory` tool, and confirms startup/discovery did not create the root.

The Python standard-library producer creates deterministic `.tar.gz` / `.zip`
archives with exactly one root `jiandu` / `jiandu.exe`, matching Bamboo's
`PluginArtifact` contract. It generates:

- `plugin.json`: OS-gated manifest with exact `v<version>` artifact URLs and
  SHA-256 over each archive's raw bytes.
- `jiandu-plugin-v<version>.tar.gz`: `plugin.json`, this guide and `LICENSE`.
- `catalog-entry.json`: the bundle's exact URL and SHA-256 for catalog review.
- `SHA256SUMS`: complete inventory for the manifest, bundle, catalog entry and
  three binary archives.

The caller pins the **bundle checksum** independently. The installer then
checks the platform archive against the checksum inside that verified bundle
before extraction. Checksums establish byte identity; publisher trust remains
the host's existing plugin policy. Publication signs both the bundle and bare
manifest: `<asset>.sig` contains the raw 64-byte Ed25519 signature as 128
lowercase hex characters, matching Bamboo's verifier. `publisher-key.json`
contains the corresponding raw 32-byte public key as 64 hex characters; it is
review evidence, not an instruction to auto-trust a new key. The consumer owner
must independently verify its origin/fingerprint and explicitly accept that
key under label `jiandu-official`. Do not set `allow_unsigned` or `insecure`,
generate a new production key as part of installation, or disable policy.

The reviewed publisher anchor is [`plugin/signing-key.pub`](../plugin/signing-key.pub).
It contains only the raw public key, never a private signing key. Its SHA-256
fingerprint over the decoded 32 public bytes is
`04f1787abfb51a5c02c45ce613fda5c3f75361029e2be01b536c96c0f5290a1c`.
Both signing and standalone verification require that anchor. A provisioned
key with a different public identity stops signing before any candidate bytes
change; a self-consistent signature/public-key pair in a download cannot
replace the reviewed identity. A rotation requires a separate public-anchor
review and corresponding consumer trust update. Verify the public fingerprint
without handling a private key:

```shell
python3 -c 'import hashlib,pathlib; print(hashlib.sha256(bytes.fromhex(pathlib.Path("plugin/signing-key.pub").read_text().strip())).hexdigest())'
```

Local packaging and validation for the release binary:

```shell
python3 -B -m unittest discover -s scripts -p 'test_*.py'
cargo build --release --locked -p jiandu-mcp --bin jiandu --features local-semantic
python3 scripts/smoke_plugin.py --binary target/release/jiandu --version 0.10.2
python3 scripts/package_plugin.py pack --platform macos \
  --binary /path/to/universal/jiandu --output target/plugin-artifacts
# Repeat pack with the real Windows/Linux binaries produced by their runners.
python3 scripts/package_plugin.py assemble \
  --artifacts target/plugin-artifacts --output target/plugin-release
python3 scripts/package_plugin.py verify --directory target/plugin-release
```

The version defaults to `[workspace.package].version`; the smoke version must
match the actual candidate. These commands do not install a plugin or touch a
memory store. Unit-test fixture bytes validate archives only and do not prove
that another platform's executable runs.

## Publication boundary

Only dispatch with `publish=true` after the protected source PR and required
checks have passed, candidate artifacts have been reviewed, and the maintainer
has chosen an **unused version** through the normal source/version review.
Both candidate signing and publication are restricted to `main` and the
`release` environment. The signing job requires the environment's
`JIANDU_PLUGIN_SIGNING_KEY` secret (unencrypted Ed25519 PKCS#8 PEM), derives its
public identity with OpenSSL 3 and requires an exact match with the committed
public anchor. It signs and verifies the assets and includes the sidecars/public
key in `SHA256SUMS`. The private key is used only in a temporary file; the
producer never creates or publishes it. Configure the environment's branch and
approval rules and key outside this workflow. Publication downloads that signed
candidate and verifies it against the public anchor before creating the exact source tag
after rejecting an existing remote release/tag (lookup errors also stop publication).
The annotated tag records the exact source/run; a non-forced push prevents a
concurrent publisher from replacing it. It then creates a release with the
verified candidate assets.
It never uploads additional bytes to an existing release or reuses a tag.
If publication is interrupted after the tag is created, stop and inspect the
remote tag/release before a maintainer repairs it; rerunning is deliberately
refused. Publishing does not run `cargo publish`, update Homebrew, or activate
Bodhi's catalog. Those are separate reviewed actions.

Record the exact source SHA, workflow run and each platform job's archive hash
and extracted executable hash when reviewing a candidate. Source-only CI and
synthetic archive tests do not replace the three runtime smoke jobs. A new
publication dispatch builds again; verify the final published inventory, both
sidecars against the committed anchor, and the downloaded archive/executable
hashes before accepting the generated catalog entry. Neither this binary
release nor its version preparation claims that `jiandu-memory` or `jiandu-mcp`
of the same version is published to crates.io.

## npm distribution for Bamboo

After the producer publishes a signed release from `main`,
`publish-plugin-npm.yml` mirrors the verified bundle, signature, manifest,
documentation and three executables in `@bigduu/jiandu-plugin`. Candidate-only
runs skip publication. The workflow uses the producer's exact release bytes
without rebuilding or executing Jiandu. Bamboo still reviews the signing key
and pins release and executable checksums separately. The CLI npm workflow
is independent.

Configure an npm trusted publisher for `bigduu/Jiandu`, workflow
`publish-plugin-npm.yml`, with direct publishing from the GitHub environment
`npm-plugin` restricted to `main`. Only the publishing job can request an OIDC
token. It publishes with provenance and needs no npm secret.

For a manual run, select `main` and enter the stable release version without
`v`. The default `verify` checks the release and any existing npm archive.
Use `publish` to recover a missing version newer than `latest`. Matching versions
are skipped and conflicting bytes fail verification. The original 0.8.0 npm
package used Bamboo's repository metadata and is compared file by file.

The one-time manual `activate` operation accepts only 0.8.0. It packages that
signed release with the npm version `0.8.0-oidc.0`, publishes under `oidc-check`
and verifies the downloaded SHA-512 and unchanged `latest`. This prerelease
is for validating trusted publishing and is outside Bamboo's release pins.

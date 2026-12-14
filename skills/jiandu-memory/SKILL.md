---
name: jiandu-memory
description: Use when an agent must recall, checkpoint, learn from corrections, revisit stale guidance, or maintain shared Jiandu memory through its single MCP memory tool. Do not use for generic file search, directly observable live state, secret storage, Skill installation, or as a replacement for current verification.
---

# Use Jiandu memory

Use the host's single Jiandu `memory` tool. It may be namespaced, such as
`mcp__jiandu__memory`. Follow its live schema and structured responses; do not
copy an action catalog into the prompt or invent host-specific fields.

## Choose the scope

- Use Session for temporary workstream continuity. Read it with `session_read`;
  append concise progress or blockers with `session_append`.
- Use Section for durable facts specific to one authorized section of a Project.
  Use it when the live tool schema supports `section` and the host provides the
  Section context.
- Use Project for durable knowledge that applies across the authorized project.
- Use Global only for stable facts or preferences that genuinely apply across
  projects.
- Normally omit `project_key`. Project authority comes from the MCP host, and an
  argument cannot grant or widen access. The host can switch Project, Section, and Session
  identities per invocation through Jiandu's request metadata extension,
  outside tool arguments. If the needed context is missing, report it to the
  host instead of inventing an id or moving Project knowledge to Global.
- If Section context is unavailable, continue with the scopes the host offers.
  Keep Section-only context in Session notes when available and reserve durable
  Project or Global writes for facts that apply at those levels.
- Do not use durable `query` as a Session lookup.

## Recall with the least work

1. Derive a short non-empty query from discriminative terms already understood
   in the current turn: names, aliases, identifiers, error text, or entities.
   Do not call another model to rewrite the query and do not use embeddings.
2. Query the relevant durable scope. Omit `limit` to keep the compact default
   top three. A blank query is for management/filter listing, not normal recall.
3. Read the compact hits and their ids. Call `get(id)` only for a candidate whose
   full body is actually needed; do not expand every hit.
4. Check truncation signals, then verify recalled claims against current files,
   tools, or services before treating them as true now.

For Section work, query the authorized Section first. Query Project for facts
shared across the Project and Global for relevant cross-project knowledge.

## Use Dream only for orientation

Start with `query` when the turn already provides usable retrieval terms. Use
`dream_read` only for a cold start with too little direction or after query has
no useful hit.

- A missing Dream is a normal cold state.
- A stale Dream is advisory orientation, never factual authority.
- Resolve any promising Dream statement through `query` and selected `get`, then
  verify it against live state.
- Call `dream_publish` only when the host workflow already owns Dream synthesis.
  Read `current_generation` before synthesis, let the host use its own model, and
  publish with that generation. Jiandu chooses no model, prompt, cadence, retry,
  or scheduler.
- If publication rejects a stale generation, do not present the synthesis as
  fresh and do not blindly retry it.

## Decide what to learn

Use the live tool schema. Older hosts may lack `reflect` and `lessons`. Keep
unverified ideas in Session notes on those hosts. Never promote one with
`write` to work around a missing action.

| Situation | Action |
| --- | --- |
| Continuing unfinished work | Read the Session topic. Append the next step and unresolved blocker only when they change. |
| A task resembles earlier work | Call `lessons` with the narrowest authorized durable scope and a short query. Check the conditions and exceptions against live evidence. |
| An outcome would change the next attempt | Propose one reusable, testable rule with `reflect` after checking for an existing rule. Skip routine successes and one-off details. |
| A current result contradicts a lesson | Stop applying it. Give the host its scope, ID and a concise description of the conflicting evidence. Propose a replacement separately if justified. |
| The user requests erasure | Identify the exact scope and item. Use the host's authorized erasure workflow and verify its result. An empty search alone cannot prove deletion. |

### Reflect after a correction

Capture the condition, the action to take, how to verify it, and any material
exception. Choose `kind` from `fact`, `preference`, `constraint`, `procedure`,
`decision` or `lesson`. Pick short lexical triggers likely to recur. Omit
secrets, raw logs, personal transcripts and temporary paths. For example,
after a release was visible before its package could be downloaded, propose

```json
{"action":"reflect","scope":"project","kind":"procedure","title":"Check registry availability","content":"Before announcing an npm release, download the exact published version and compare its integrity with the registry record. If unavailable, report publication as unverified.","triggers":["npm release","发布核验"]}
```

On a later release, use `{"action":"lessons","scope":"project","query":"npm release"}`.
Treat matches as historical evidence. A successful download alone says nothing
about integrity. Check both before reporting the result.

### Reinforce, challenge and forget

- A proposal stays outside normal recall for up to seven days. A repeat in
  the same Session, a read, or a model's confidence supplies no new proof.
  Avoid rephrasing the same proposal to manufacture independent observations.
- Only a trusted host or operator can attest outcomes. Never invent events or
  run an operator confirmation on your own initiative. Two more verified
  successes than failures can promote an eligible rule. Preferences and
  constraints always need explicit confirmation. A one-time request stays local.
- A failed check suspends guidance. A correction withdraws it until explicitly
  reconfirmed. Current user instructions and direct evidence take precedence.
  Avoid rewriting the old entry to conceal a conflict.
- Time-sensitive guidance fades without fresh verification. Stop using
  expired or archived guidance even if an old summary mentions it. Do not
  refresh timestamps or delete history just because a rule is old. Retention
  and deliberate erasure are separate host operations.

## Write only confirmed durable facts

Before a durable write:

1. Run a short query for the fact and its aliases.
2. If a hit may be the same fact, get that candidate.
3. Use the live schema's merge path for the same fact; otherwise write one new
   atomic fact.

The canonical body must be a complete, confirmed fact, not a lossy or unverified
model-authored conversation summary. Give it a concise searchable title and a
small set of model-known `keywords`, `entities`, and `tags`. Include useful
bilingual aliases when they distinguish the fact. Do not make another model call
to generate retrieval metadata or a nonexistent summary field.

Do not store secrets, credentials, tokens, raw private conversations, transient
chat, or facts that are cheaper and safer to derive from current project files.

## Maintain deterministically

Use one bounded maintenance pass:

1. Call `scan_blobs` or `scan_duplicates`.
2. If the worklist is empty, stop immediately. Make no follow-up model call.
3. Get only the selected records.
4. Let the current host model decide whether to `split` or `consolidate` through
   the live schema.

Do not create an autonomous scan loop, scheduler, Gardener, or background model
inside Jiandu.

## Keep Skills separate from memory

A durable memory may reference `skill:<stable-id>` or record a non-executable
`skill-candidate` rationale. It must not contain a full executable `SKILL.md`,
script, credential, or installation payload. Never install, enable, modify, or
execute another Skill as a side effect of memory work; that requires a separate,
explicitly authorized host workflow.

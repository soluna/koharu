# koharu-agent

Koharu's agent and the tools it works with.

The thirteen shared tools work on one open project through scene queries and edits,
pipeline runs and the renderer. The desktop app adds project lifecycle, import,
export and fork-specific translation tools for both the built-in Agent and MCP.
References to established products are under [Sources](#sources).

## Goal

An agent changes a project the way the user does, through the same edits and
runs. Scene edits appear in the editor and participate in undo history.
Both entry points can start with the project library and no open project.
The scene and the pipeline know nothing of tools.

## 1. Tools

| Tool | Does | Only reads |
|---|---|---|
| `get_project` | the pages in order, each with how many blocks it has and how many are translated | yes |
| `get_page` | a page's size, its scan, and its layers nested in reading order: panels, balloons, and blocks, each block with its source and translation | yes |
| `get_layer` | one layer with all its values, and what's inside it as `get_page` answers it | yes |
| `get_texts` | visible story text across pages, filterable by pages, substring query, or untranslated blocks | yes |
| `edit` | the scene's ops, applied as one undo step under a label, or previewed against `preview_page` without committing | no |
| `run` | starts a pipeline run on the project, some pages, some blocks, or a painted area, and answers its id at once | no |
| `wait` | waits up to 30 seconds for a run to end, or summarizes the open project’s runs when `run` is omitted | yes |
| `stop` | stops every run, running and queued; what they finished stays | no |
| `unload` | unloads every model the pipeline loaded once the GPU's current work ends, as Edit → Unload Models does; a later run loads what it needs again | no |
| `view` | the page as the editor draws it (`rendered`), its scan alone (`original`), artwork with cleanup but no text layers (`unlettered`), side-by-side `compare` (`original` \| `unlettered` \| `rendered`), or a block's raw mask in pink over the scan (`mask`), whole or a region of it, as a JPEG 1,280 pixels on its longer side | yes |
| `review_page` | inspects block roles, dispositions, mask and repair coverage, rendered type sizes, missing glyphs, overflow, out-of-page lines, and possible line overlaps | yes |
| `review_project` | summarizes per-page readiness, pending blocks, preservation, annotations, cleanup, flags, and overlaps across the project or selected pages | yes |
| `relayout` | re-runs placement on selected pages or blocks as one undo step without changing text or calling models | no |

- **Schemas** inline every subschema, because some providers refuse one that
  refers to definitions, and name no meta-schema, which a model has no use
  for. `edit`'s schema leaves out what an agent never sends, such as file
  bytes and raw pixels, and gives a new layer's schema in its description,
  where it names each type once: inlined, they repeat until it takes more
  than a small model's context. An edit that doesn't fit it fails with what's
  wrong.
- **Part of a text** is styled, or given ruby, by its spans, the whole text in order
  as `get_page` answers it, so a model counts no characters.
- **What's sent whole is small.** The outline that goes with every request has
  each page's id and progress and no more, and `get_page` gives a path's bounds
  for the path and leaves out attributes, masks, and clean-ups, as Figma's
  `get_metadata` answers "just basic properties such as the layer IDs, names,
  types, position and sizes" for a closer call to fill in [Figma MCP].
- **Read-only tools say so**, with MCP's tool annotations [MCP schema].
- **No undo history.** The scene's history query isn't a tool: an agent has no
  undo to act on it with, and each `edit` answers the history with what it
  changed.
- **A region fills the view**, enlarged, as the zoom of Claude's computer use
  scales one to fit its screenshots, so a model reads text too small for it on
  the whole page [Claude computer use].
- **The scan alone** shows what a block's source says after its clean-up covers
  it, as the canvas shows it to the user.
- **Errors reach the model word for word**, because the message is what lets it
  correct itself.
- **Project tools require an open project.** A project tool finds the open
  project when it runs, not when it's made, so the tools can be listed with none
  open, and a call then fails with "no project is open". Desktop lifecycle
  tools remain available so either agent can create or open one.
- **A long run** is started by `run`, which answers at once, so the model can
  do something else meanwhile, and followed by `wait`, which waits up to 30
  seconds, as Codex's command tool waits for a running command before it
  answers [Codex unified exec].
- **The app adds its own tools.** The agent and the MCP server call the tool
  set they're given. The desktop app registers its tools once for both.
  A project tool finds the open
  project as these do, and makes its schema with the same inlining.

## 2. Desktop tools

The desktop toolset adds operations owned by `koharu-desktop`:

| Tool | Does |
|---|---|
| `list_projects` | lists projects in the Koharu library |
| `create_project` | creates and opens a project |
| `open_project` | closes the current project and opens a library project |
| `get_open_project` | reports the current project name, path, revision, and page progress |
| `close_project` | closes the current project and stops its pipeline |
| `delete_project` | deletes a project after `confirm: true` |
| `import` | imports local images, archives, PDFs, or folders |
| `export` | writes project pages to local image, PSD, CBZ, or PDF output |
| `get_translation_profile` | reads the project's translation sidecar |
| `save_translation_profile` | atomically saves the project's translation sidecar |
| `discover_glossary_candidates` | previews terms and evidence with the selected translator, which may incur hosted usage |
| `preview_glossary_apply` | previews glossary replacements |
| `apply_glossary` | commits glossary replacements as one edit |
| `normalize_chinese_punctuation` | normalizes punctuation on one page or every page |
| `get_mcp_status` | reports MCP startup, running address, or startup error |

Both entry points use the same desktop toolset. Each call resolves its project
through the run's `ToolContext`. The built-in Agent can create a project, import
pages and inspect them in one request. Its chat lives on the app so it can
follow the Agent between projects. Manual and external switches reset it.

## 3. Runs

| Part | Model | Cite |
|---|---|---|
| request | the system prompt, Koharu's own and not a setting, since it describes Koharu's tools and project document, then the open project’s outline, when available, as a document ahead of the history, kept out of it, so the model sees only the project's latest state | |
| turns | as many model calls as the request takes: a run ends when the model answers without a tool call, or is stopped | |
| arguments | every call is held to its tool's schema before it runs, and a call that doesn't fit is skipped with the reason, since a local model has no grammar holding it to the schema | |
| corrections | a call whose arguments aren't a JSON object goes back to the model with what's wrong, and the third turn in a row with one fails the run; a call to a tool that isn't there goes back with the tools' names, and a run's third fails it | |
| window | before each of a run's model calls, older messages are summarized if the call wouldn't fit the model's window, a tool call kept with its result | pi compacts before a prompt and before a request after tool results [pi compaction] |
| too long | a request refused as too long before any tool ran compacts the conversation and starts over once; after a tool ran, the project may have changed, so the run fails | |
| stopping | dropping a run stops it; an edit already applying finishes whole | |
| after | the conversation keeps the run's messages, so the next request continues it | |

`edit`, `import`, `export`, glossary mutations, punctuation normalization, relayout, `view`, and
`run` accept an optional `expected_revision`. Koharu checks it while holding the
scene session lock and refuses a stale operation without writing. For a run,
this applies to queueing. Profile saves can guard the scene revision while the
sidecar itself has no revision. `run` also
accepts a strict typed `overrides` object for one run. It can set stage models,
detector flags, an inpainter prompt, and translator options without changing
saved defaults or exposing provider credentials.

### Continuing an existing chapter

Read `wait({})` and `review_project({"plan":true})` on the current project.
The plan includes fresh and ready pages, so `only_flagged` cannot be true.
Use `run` with `resume:true`, its `expected_revision` and exactly one stage.
Only untouched scans accept a `pages` target for detection. Other stages
require a subset of the matching `blocks` list. An ineligible target rejects
the request as a whole. The check and queue operation hold the session lock.
Conflicting block writes after queueing are skipped individually and reported
in `wait` as `conflicts`. Read a fresh plan after each stage.

For `annotate`, the agent places an independent text layer and binds it in
the same edit. A missing or unreadable linked note goes to review. See the
[recipes](../../.agents/skills/koharu-manga/references/tools.md) for examples.
The project stores decisions. Run history lasts for the current process.

## 4. MCP

| Part | Model | Cite |
|---|---|---|
| transport | Streamable HTTP at `/mcp`, on this machine only | MCP's Streamable HTTP transport [MCP transports] |
| browsers | a request with an `Origin` is refused, since a browser sends one and an MCP client doesn't | MCP asks a server to validate `Origin` and a local one to bind to localhost only [MCP transports] |
| calls | checked against the tool's schema before they run, and run through the desktop MCP toolset on whichever project is open | |
| answers | text and JSON as text, `view` as an image | |

## 5. Settings

| `[agent]` | Default | Does |
|---|---|---|
| `model` | none | the agent's model, a `vendor/model` reference |
| `reasoning` | the model's own | how much the model reasons: `off` or an effort level, one word |

## Sources

Read in November 2026.

- Model Context Protocol: [MCP schema], [MCP transports]
- Agents: [pi compaction], [Codex unified exec], [Claude computer use], [Figma MCP]

[MCP schema]: https://modelcontextprotocol.io/specification/2025-06-18/schema#toolannotations
[MCP transports]: https://modelcontextprotocol.io/specification/2025-06-18/basic/transports
[pi compaction]: https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/docs/compaction.md
[Codex unified exec]: https://github.com/openai/codex/blob/71a4c070369fb761e51fd71009107f398d9f0f81/codex-rs/core/src/unified_exec/mod.rs#L66-L70
[Claude computer use]: https://platform.claude.com/docs/en/agents-and-tools/tool-use/computer-use-tool
[Figma MCP]: https://developers.figma.com/docs/figma-mcp-server/tools-and-prompts

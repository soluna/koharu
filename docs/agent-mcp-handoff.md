# Koharu Agent and MCP handoff

This document is the working contract for agents that extend Koharu's Agent and MCP integration. It records the user scenarios, ownership boundaries, tool plan, implementation status, and verification plan.

## Goal

An agent should be able to operate a Koharu project through a conversation. The intended local workflow starts with project creation, imports pages, runs translation, inspects rendered results, applies corrections, and exports the result. The user can keep correcting the project in the same conversation.

The project file remains the source of truth. Agent calls go through `koharu-scene::Session`, `Edit`, `Query`, `koharu-pipeline::Pipeline`, and the desktop application's `App` and `Library`. Agents must not edit the SQLite project file directly and must not drive the editor through browser automation.

The Projects screen and editor share a single in-app Agent conversation. Both the in-app Agent and local MCP expose 28 tools. The in-app Agent can create a project and use it in the same request. Selecting a different model starts fresh model context. Manual and external switches end the in-app conversation. A project switch requested by that conversation preserves it.

## Five changes to maintain

| User need | Implementation and guardrail |
| --- | --- |
| Start without a project | `StartView` hosts the existing `AgentPanel`. Each request gets a `ToolContext` with a weak desktop reference and optional run ID. The project lookup happens for every tool call. The request outline is omitted until a project exists. |
| Override one run | `RunOverrides` merges the allowlisted fields into a copy of the current pipeline settings. The pipeline owns model enums and target-language validation. |
| Avoid overwriting a human change | Read `revision` with the scene and pass it back as `expected_revision`. The session checks it under the same lock as the edit or queue operation. |
| Switch safely | `App::lifecycle` serializes library operations through their result snapshots. Its workers detach the canvas on the main thread before releasing the file lock. A closed session rejects outstanding writes even while an old tool holds its handle. |
| Diagnose MCP | The title bar listens before fetching its status snapshot. A status event wins over an older snapshot. The built-in Agent can inspect the bind error while an external client cannot reach the endpoint. |

The `project` event carries `name` and `keep_chat`. A lagged scene refresh keeps the chat. A separate `projects` event refreshes the library after a deletion even on the start screen. Keep lifecycle work off the UI thread. Detaching the canvas waits for that thread to finish pending typing. Never hold the project or session mutex during that wait.

## Ownership map

| Component | Owns | Agent boundary |
| --- | --- | --- |
| `koharu-agent` | shared project tools, tool schemas, Agent loop, MCP transport | generic tools and context injection |
| `koharu-desktop` | current project, library, import/export, translation sidecar, renderer preferences, desktop MCP tool adapters | lifecycle and fork-specific tools |
| `koharu-scene` | `.khr` structure, transactions, revisions, undo history, change events | all scene writes use `Session::apply` |
| `koharu-pipeline` | detection, recognition, inpainting, translation, run history | all processing uses `Pipeline::run` |
| `koharu-llm` and `koharu-config` | model connections and encrypted credentials | keys never enter model context |

Important seams are documented in the following files.

- `crates/koharu-agent/src/tools.rs`
- `crates/koharu-agent/src/mcp.rs`
- `crates/koharu-agent/src/agent.rs`
- `crates/koharu-desktop/src/app.rs`
- `crates/koharu-desktop/src/commands/agent.rs`
- `crates/koharu-desktop/src/commands/import.rs`
- `crates/koharu-desktop/src/commands/export.rs`
- `crates/koharu-desktop/src/commands/translation.rs`
- `crates/koharu-desktop/src/commands/processing.rs`
- `crates/koharu-scene/src/session.rs`
- `crates/koharu-scene/src/edit/mod.rs`
- `crates/koharu-pipeline/src/request.rs`
- `crates/koharu-pipeline/src/stages/translate/project_profile.rs`

## Scenario catalogue

This is the product scope, including proposed scenarios. Use the tool tables and phase checklist below for current availability. Cross-page story text search (`get_texts`) and layout edit previews (`edit.preview_page`) are available. The history menu, gallery search, persistent provider configuration and a natural-language mask builder have no standalone Agent tools.

### Project lifecycle

1. List all projects in the Koharu library.
2. Create a named project and open it.
3. Open an existing project by library name.
4. Close the current project.
5. Switch from one project to another.
6. Inspect the current project name, ID, file path, revision, page count, and translation progress.
7. Delete a project after an explicit confirmation.
8. Recover from an invalid project name with the validation error returned by `Library`.
9. Detect that no project is open and ask for a lifecycle action rather than attempting a project edit.

Recommended lifecycle defaults are that creation opens the new project, opening a project closes the current one, and closing a project stops its pipeline runs.

### Import and source preparation

1. Import one image from an absolute local path.
2. Import a folder of images in stable name order.
3. Import ZIP and CBZ archives.
4. Import RAR and CBR archives.
5. Import PDF pages.
6. Import AVIF and JPEG XL images.
7. Import a long strip and let Koharu split it at gutters.
8. Add more pages after the current last page.
9. Inspect the imported page count and page dimensions.
10. Re-import only a selected source file into a new project.
11. Search an installed gallery extension.
12. Browse a series and chapter through an extension.
13. Download a selected chapter into a project.
14. Handle missing, unreadable, relative, or unsupported paths with an actionable error.

The first implementation covers local imports through the existing `import` tool. Gallery search and chapter download remain an optional extension layer.

### Inspection before processing

1. Read the project outline and translation progress.
2. Read one page's layers in reading order.
3. Read one layer with its full attributes, mask, cleanup, and text content.
4. Read all visible story text for search and consistency checks.
5. View a rendered page.
6. View the original scan without translated layers.
7. View a page region around a small text block.
8. Compare a rendered page with its original scan.
9. Inspect a page after each processing stage.
10. Inspect pipeline events after a delayed client reconnects.
11. Read the current scene history before deciding whether a new edit is necessary.

### Translation and processing

1. Run detection, recognition, cleanup, and translation on the whole project.
2. Run only selected stages on the whole project.
3. Run selected stages on a page list.
4. Run selected stages on specific text blocks.
5. Run inpainting on a selected area.
6. Wait for a run in 30-second windows and continue until it ends.
7. Inspect a failed page and retry only that page.
8. Retry one failed text block.
9. Stop all queued and running processing jobs.
10. Unload loaded models to release GPU memory.
11. Re-run translation after changing a project translation profile.
12. Re-run only lettering after a manual text correction.
13. Process a newly imported page without rerunning earlier pages.
14. Apply a typed per-run model or stage override without saving it.

The pipeline supports project, page, block and area targets. Use `run.overrides` for temporary changes. Omitted fields inherit the active settings.

### OCR correction

1. Locate a suspicious source string in page or story results.
2. View the original region at a larger scale.
3. Correct the source text without changing the translation.
4. Correct a translation without changing the source.
5. Replace a whole text block.
6. Edit individual rich-text spans and ruby annotations.
7. Preserve existing authored content outside the requested block.
8. Detect a locked layer and report that it was skipped.
9. Apply several related OCR corrections as one undoable scene edit.

### Glossary and terminology

1. Read the project glossary.
2. Discover proper-noun candidates from source text.
3. Preview glossary replacements without committing them.
4. Add or revise glossary entries.
5. Apply selected glossary entries across visible, unlocked translated blocks.
6. Apply aliases consistently.
7. Inspect the number and locations of replacements.
8. Undo a glossary application from the normal editor history.

### Translation style and punctuation

1. Read the project translation profile.
2. Change translation style.
3. Choose honorific handling.
4. Choose sound-effect handling.
5. Update translator instructions.
6. Change Chinese punctuation policies.
7. Normalize punctuation on one page.
8. Normalize punctuation across all pages.
9. Fail closed when the sidecar profile is malformed.
10. Keep profile writes atomic and serialized.

The translation profile remains beside the project as `<project>.khr.translation.json` unless a future project-format upgrade explicitly moves it. Profile edits are project-level configuration changes and do not enter the scene undo stack.

### Lettering and layout

1. Inspect a block's frame and text style.
2. Correct text content and rich-text spans.
3. Change font, size, alignment, line height, tracking, and stroke policy through scene edits.
4. Move or transform a text layer.
5. Relayout one translated page with the current renderer preferences.
6. Preview a proposed layout edit before committing it.
7. Identify overflow by comparing `get_page` data and `view` output.
8. Apply a layout change as one undo step.
9. Keep manual changes when a pipeline rerun does not need to touch them.

### Visual cleanup and inpainting

1. View original and rendered regions around a cleaned bubble.
2. Re-run inpainting on a page or area.
3. Place inpaint output on a new layer or an existing target layer.
4. Inspect a failed inpaint stage and retry after changing its target.
5. Use an editor-created mask when conversational region selection is not precise enough.
6. Add a future conversational region helper that accepts a page rectangle and mask description.

### Export and delivery

1. Export all pages as PNG, JPEG, WebP, AVIF, or JPEG XL.
2. Export layered PSD files.
3. Export a CBZ archive.
4. Export a PDF.
5. Export selected pages only.
6. Write to an absolute destination path.
7. Refuse an incompatible destination extension.
8. Report files written before an export failure.
9. Detect a destination collision before an explicit overwrite request.
10. Reopen the exported project or archive for a final spot check.

### Conversation and correction loops

1. Ask the agent to translate a project and wait for completion.
2. Ask it to inspect only failed pages.
3. Ask it to correct a page based on a screenshot.
4. Ask it to apply a global terminology rule.
5. Ask it to preserve a manual page while processing the rest.
6. Ask it to report unresolved errors rather than guessing.
7. Continue a conversation after each tool result.
8. Start a fresh conversation after a model change or a manual project switch.
9. Re-read the project after a concurrent human edit.
10. Reject an edit when `expected_revision` does not match the current scene revision.

### Reliability and security

1. Start MCP with no project open and still list lifecycle tools.
2. Call a project tool with no project open and receive a clear error.
3. Switch projects during processing and stop the old pipeline. Preserve a chat that requested the switch.
4. Ensure an old tool call cannot write to a newly opened project.
5. Keep MCP bound to loopback.
6. Reject browser-originated requests.
7. Show a clear startup failure when port 7878 is occupied.
8. Keep provider keys and custom headers out of tool outputs.
9. Require explicit confirmation for deletion.
10. Record affected pages, affected layers, and revision in mutation results.
11. Show MCP startup, running, and port-conflict failure state in the title bar and through `get_mcp_status`.

## Tool contract

### Shared tools

These remain owned by `koharu-agent`.

| Tool | Purpose |
| --- | --- |
| `get_project` | project outline and translation progress |
| `get_page` | page tree, source, translation, and bounds |
| `get_layer` | complete layer data |
| `get_texts` | search visible story texts across pages (filter by pages, substring query, or untranslated) |
| `edit` | one transactional scene edit, or non-destructive preview via `preview_page` |
| `run` | asynchronous pipeline request |
| `wait` | run history for up to 30 seconds, or summary of the open project’s runs when `run` is omitted |
| `stop` | stop all pipeline runs |
| `unload` | release loaded models |
| `view` | rendered composite, original scan, unlettered artwork, side-by-side `compare`, or block mask overlay |
| `review_page` | read-only inspection of block roles, masks, cleanup, type sizes, missing glyphs, overflow, and line overlaps |
| `review_project` | per-page readiness, pending blocks, flags and overlaps. Use `plan:true` to include explicit targets and skip reasons. `only_flagged` excludes fresh and ready pages and cannot be combined with a plan |
| `relayout` | re-run placement on selected pages or blocks as one undo step |

`edit` accepts an optional `expected_revision`. When supplied, Koharu checks it while holding the scene session lock and refuses the edit if another writer changed the project. `run` accepts the same guard.

For chapter recovery, check `wait({})` and use [the continuation procedure](../.agents/skills/koharu-manga/references/batch-recovery.md). A guarded `run` requires `resume:true`, a current revision and explicit targets for one stage. Review the resulting scene before each subsequent stage. Report any page failures and block conflicts. Empty detector results require a visual check before recording `set_text_check` with `result:"no_text"`.

`run` also accepts a strict typed `overrides` object for one run. It can override detector, recognizer, inpainter, and translator model settings plus detector flags, an inpainter prompt, translator target, translator instructions, and translator vision. Provider credentials, custom headers, and endpoints are never part of this object.

### Desktop tools

These are owned by `koharu-desktop` and are available in the built-in Agent and desktop MCP. The standalone `serve` example only has the thirteen shared project tools.

| Tool | Purpose |
| --- | --- |
| `list_projects` | list library project names |
| `create_project` | create and open a project |
| `open_project` | open a library project |
| `get_open_project` | report the current project name, path, revision, and page progress |
| `close_project` | close the current project |
| `delete_project` | delete a named project after confirmation |
| `import` | import local pages through the existing importer |
| `export` | export pages through the existing exporter |
| `get_translation_profile` | read the project sidecar profile |
| `save_translation_profile` | atomically save the project sidecar profile |
| `discover_glossary_candidates` | discover source-text candidates |
| `preview_glossary_apply` | preview replacements |
| `apply_glossary` | commit glossary replacements |
| `normalize_chinese_punctuation` | commit punctuation changes |
| `get_mcp_status` | report MCP startup, running address, or the startup error |

### Revisions and overrides

The project document, `get_open_project`, `get_project`, `get_page` and `get_layer` include the scene revision. It is distinct from the file format's `version` and the project's stable ID. Read it again after reopening a file or when a run finishes. Use the new revision only after reviewing any concurrent changes.

| Operation | When the optional `expected_revision` is checked |
| --- | --- |
| `edit`, `import` | At commit, including after file decoding |
| `view` | Before rendering the page or mask overlay |
| `preview_glossary_apply`, `apply_glossary`, `normalize_chinese_punctuation`, `relayout` | Before computing the change, including a no-op |
| `save_translation_profile` | Before writing the complete sidecar. Scene revisions do not track two competing sidecar saves. Read the current profile and preserve unrelated fields. |
| `run` | Before planning and queueing. The scene stays editable during inference. Conflicting writes are skipped. |
| `export` | Check before rendering, at each page and immediately before publishing staged files. Use a new output directory. If a filesystem error interrupts a series of renames, the error lists published files. |

A request to translate recognized text once can use these arguments.

```json
{
  "target": "project",
  "stages": ["translate"],
  "overrides": {
    "translator_target": "zh-Hans",
    "translator_instructions": "Follow the project glossary.",
    "translator_vision": false
  }
}
```

The full field list is `detector_model`, `detector_onomatopoeia`, `detector_style`, `recognizer_model`, `inpainter_model`, `inpainter_prompt`, `translator_model`, `translator_target`, `translator_instructions` and `translator_vision`. Use the tool schema for current enum values. Translator references use a configured prefix and model ID. A valid reference can still fail during provider connection or weight loading. Pass the returned numeric ID to `wait` as `{"run": 0}` for run 0. Repeat until the final event has `kind: "ended"`, then check `outcome.kind` and any failure details.

### Result shapes

| Tool group | Result |
| --- | --- |
| `create_project`, `open_project`, `get_open_project` | `name`, `path`, `revision`, `project` with ID and page summaries. The current-project query returns null when closed. |
| `edit`, `import` | Native scene `Change` with `revision`, created objects, page and layer changes, and history |
| `apply_glossary`, `normalize_chinese_punctuation`, `relayout` | `project_id`, `revision`, `affected_pages`, `affected_layers`, `changed_layers`, and the native `change` or null for no change (`warnings` on desktop helpers) |
| `get_translation_profile`, `save_translation_profile` | Complete profile. This file lives outside the scene history. |
| `run`, `wait` | Run ID, ordered pipeline events, or `project_id`, `revision` and the current project’s `runs` when `run` is omitted |
| `export` | Output paths. Existing files at the target can be overwritten. |

## Implementation phases

### Phase 0

- [x] Audit the existing agent, MCP, scene, pipeline, and fork-specific code.
- [x] Record this handoff and scenario catalogue.
- [x] Define the desktop mutation return envelope.
- [x] Make malformed translation profiles fail closed in the translation pipeline and desktop callers.
- [x] Serialize profile sidecar access within one Koharu process.

### Phase 1

- [x] Resolve the live project for each tool call from both MCP and the in-app Agent.
- [x] Add lifecycle tools.
- [x] Use one `App` lifecycle implementation from Tauri and MCP.
- [x] Support create -> import -> inspect -> run -> wait -> export.
- [x] Test a single in-app run from no project through create, import and inspection with a scripted completion model.
- [x] Exercise MCP project creation and import against an isolated desktop library.

### Phase 2

- [x] Expose translation profile operations.
- [x] Expose glossary discovery, preview, and application.
- [x] Expose Chinese punctuation normalization.
- [x] Expose page relayout.
- [x] Add a uniform revision and affected-object envelope to desktop mutation tools. Shared `edit` and desktop `import` return native `Change` values.

### Phase 3

- [ ] Consider persisted model and renderer preferences separately from per-run overrides.
- [x] Add strict typed per-run overrides.
- [ ] Add gallery tools if online content is part of the product workflow.
- [ ] Add a conversational area-mask helper if tests show it is needed.

### Phase 4

- [x] Add lifecycle operation gating.
- [x] Add a visible MCP server status and startup failure details. The server binds to loopback without client authentication. A local process can use the tools.
- [x] Guard scene edits, imports, queueing, profile saves and review tools with optional `expected_revision`.
- [x] Exercise concurrent opens, close, stale writes and port binding failures.
- [ ] Add broader provider-specific secret-redaction and crash recovery coverage.
- [x] Check the Projects dialog, editor controls and MCP startup status over desktop CDP.

## Verified scope

The focused debug checks passed 34 Rust tests and 15 frontend tests. The TypeScript, lint and formatting checks passed. The Windows and Linux desktop interfaces have not been exercised.

| Check | Evidence and limits |
| --- | --- |
| In-app conversation | A scripted completion model created a project, imported a page and read it in a single request starting with no project. |
| Desktop MCP | An isolated macOS debug library exposed 25 tools over Streamable HTTP. A small local image was imported and read back. Old revisions, unknown override fields and unconfirmed deletion were rejected. |
| Processing | A translate-only request with temporary settings completed on a page without text blocks. Malformed profile JSON produced a failed run. This checks dispatch and failure reporting. |
| Project switching | Concurrent opens and a close returned the requested projects with their own page counts. Immediate reopening preserved the project ID. Deletion in MCP refreshed the Projects screen. |
| Desktop UI | CDP checks covered the Projects dialog, the editor composer and activity controls, keyboard focus on the MCP badge and the bind error with port 7878 occupied. After the port was released and Koharu restarted, the badge and `get_mcp_status` both showed the running address. The native canvas was captured through the desktop harness. |

Real manga OCR, translation quality, manual corrections and final export with a user-selected model still need a full acceptance run. Keep that separate from the focused checks below.

## Verification checklist

Use the debug profile. Regenerate bindings from Rust whenever events or commands change.

```sh
cargo gc run -p koharu-desktop --bin ipc
node_modules/.bin/oxfmt packages/ipc/src/protocol.ts
cargo gc test -p koharu-agent -p koharu-desktop -p koharu-pipeline -p koharu-scene --lib -- \
  commands::agent::tests app::tests::mcp_reports tools::tests agent::tests mcp::tests \
  pipeline::tests project_profile::tests session::tests::an_edit_that_runs_out
cd packages/koharu
node_modules/.bin/tsc --noEmit
node_modules/.bin/vitest run tests/lib/runtime.test.ts tests/components/mcp-status-badge.test.tsx tests/components/welcome.test.tsx tests/components/activity-center.test.tsx
```

Use an isolated project library. For UI checks connect a CDP MCP server to the debug endpoint on port 4000. Capture the composited canvas using the desktop's `capture` command. Keep test files, provider secrets, screenshots and model caches out of the repository.

For the switch regression, use two scratch projects with different page counts. Send both `open_project` calls and a `close_project` call concurrently. Each open must describe the requested project regardless of the final selection. Reopen the first project immediately, check its ID and read its fresh revision. After closing it, delete only the second scratch project and check that the Projects screen refreshes. For the port test, start Koharu with a temporary loopback listener on 7878. Check the keyboard-accessible status message, release the listener and restart Koharu to verify the running address.

Required tests for the first implementation are listed below.

1. MCP still refuses browser `Origin` requests.
2. MCP lists lifecycle tools with no project open.
3. `create_project` creates and opens a project.
4. `open_project` switches projects and stops the previous pipeline.
5. `delete_project` refuses without confirmation.
6. `import` works after a project is created through MCP.
7. Profile, glossary, punctuation, and relayout tools share the Tauri helpers.
8. A malformed profile fails closed.
9. No tool result contains API keys or custom provider headers.
10. A mutation result identifies its revision and affected objects.
11. The title bar and `get_mcp_status` expose MCP startup and port-conflict failures.

The final acceptance flow is listed below.

```text
list_projects
create_project
import
get_project
run
wait
get_page
view
edit
get_translation_profile
save_translation_profile
preview_glossary_apply
apply_glossary
normalize_chinese_punctuation
relayout
export
```

## Decisions that still need product confirmation

The current implementation uses the following defaults.

- `create_project` opens the new project immediately.
- `open_project` closes the current project and stops its pipeline runs.
- Only one project is active in a desktop process.
- `delete_project` requires `confirm: true`.
- MCP stays loopback-only for the first release.
- Provider credentials remain configured in Koharu and never become MCP arguments.
- The MCP address stays fixed at `127.0.0.1:7878`. A port conflict leaves the server unavailable, reports the bind error in the title-bar status, and does not silently choose another port.
- The profile sidecar remains outside the `.khr` scene undo stack.
- Gallery search and download are a later optional phase.

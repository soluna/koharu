# Batch workflows and recovery

## Execution modes

| Mode | Pipeline stages | Visual QA | Typical use |
| --- | --- | --- | --- |
| Quick reading pass | `detect`, `recognize`, `translate`, targeted `inpaint`, `relayout` on translated blocks | `review_project(only_flagged=true)` + spot-check `compare` on flagged or complex pages | Fast comprehension of a chapter |
| Full publication pass | `detect` (with `style` & `onomatopoeia`), `recognize`, cross-volume glossary check via `get_texts`, page-order `translate`, confirmed-block `inpaint`, targeted `relayout` | `review_project` clean + `compare` crop inspection on every edited page and `mask` checks on high-risk art | Release-quality lettering & cleanup |
| Clean plates | `detect` (only on fresh pages), explicit `inpaint` on requested blocks or areas | `unlettered` / `compare` check on every cleaned region; `cleanup_without_translation` is expected | Removing text for external lettering |
| Review-only audit | None (read-only) | `review_project`, `review_page`, `get_texts`, `view(mode="compare")` | Defect reporting without changing the project |

## Long-volume chunking

1. **Calibrate first (2–5 representative pages):** Cover a normal dialogue page, a dense page, a stylized/SFX page, and a complex background page. Confirm direction, font style policy, SFX policy and glossary entries before processing the rest.
2. **Batch inventory:** Run `detect` and `recognize` on fresh pages in chunks of 10–20 pages without `inpaint`. Check `wait` after each chunk for page-level `failed` events.
3. **Cross-volume consistency:** Run `get_texts` (with `query` for recurring names/terms and `untranslated: true` for gaps) and `discover_glossary_candidates` when available. Confirm spellings before translating.
4. **Translate in page order:** Send approved dialogue pages in order so history carries forward. Exclude protected, hand-lettered and uncertain blocks beforehand.
5. **Clean and relayout per chunk:** Run `inpaint` on confirmed replacement blocks only, then `relayout` on those blocks. Check `review_project` with `only_flagged: true` and inspect every flagged page with `review_page` and `view(mode="compare")`.
6. **Preview tricky fixes:** Use `edit` with `preview_page` to verify short rewrites, manual bounds or font adjustments won't introduce `overflow`, `outside_page`, `missing_glyphs` or `overlaps` before committing.

## Recovery after interruption or context reset

Start by inspecting the project and avoid redetecting pages with existing work.

1. Call `get_open_project` (desktop) and `get_project` to confirm project ID, page order and current `revision`.
2. Call `wait` with `{}` and check `project_id` against step 1. Only runs for the open project are returned. Let active work finish before planning overlapping changes. Note any `failed` events even if a run ended with `outcome.kind: "done"`.
3. Call `review_project` with `{"plan":true}` for all pages in scope. A flag-only list omits fresh and ready pages.
   - `fresh` — no blocks, panels, balloons or text layers. Check the scan before running `detect` and `recognize`.
   - `needs_recognition` — visible blocks need OCR. Inspect crops first and run `recognize` only on the unresolved block IDs.
   - `in_progress` — one or more recognized blocks are still pending. This includes partially translated pages. Resolve only `pending` blocks, respecting locks, approved originals and annotations.
   - `needs_review` — inspect flags, overlaps, hidden work and existing structure with `get_page` and `review_page`. Never redetect a page just because all blocks are hidden. Check the image with `view(mode="compare")` before deciding whether to retry.
   - `ready` — all visible blocks are accounted for and the structural checks passed. Still check the images for missed regions, residual source text and damage to the art.
4. Summarize the proposed changes and exclusions. For each stage use [the guarded run recipe](tools.md#continue-an-unfinished-chapter) with `resume:true` and the plan revision. Narrow the IDs to the approved scope. Inspect the scan before detecting and verify words and mask coverage before cleaning. For `no_detections` check the original before recording `no_text`. A confirmed page stays ready after reopening.
5. Wait for the run to end. Check page failures and block conflicts. Reread the plan after every edit or run. If a target stays unresolved, inspect what happened before retrying. Leave manual layouts intact.
6. For a requested export, pass the reviewed revision to `export`. Reopen the result, verify the order and joined strips, and report unresolved areas and uninspected pages.
7. Remember that `wait({})` only reflects runs in the current server process. After a full app restart, rely on `review_project`, `get_page`, `get_layer` and `get_texts` to reconstruct state from the `.khr` file.

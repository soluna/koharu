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

Never restart detection on a partially completed book. Run this exact read-only sequence first:

1. Call `get_open_project` (desktop) and `get_project` to confirm project ID, page order and current `revision`.
2. Call `wait` with `{}` to inspect every queued, active, completed or failed run in memory without blocking. Note any `failed` events even if a run ended with `outcome.kind: "done"`.
3. Call `review_project` with `{}` to classify every page:
   - `fresh` — no visible blocks yet; safe for `detect` + `recognize`.
   - `needs_recognition` — visible blocks with blank OCR; inspect crops before assuming recognition failed, then run `recognize` only on those blocks or pages.
   - `in_progress` — recognized blocks with no translation or cleanup yet; proceed to terminology check and `translate`.
   - `needs_review` — flagged blocks, missing glyphs, overlaps or cleanup/translation mismatches; inspect with `review_page` and `view(mode="compare")` before deciding whether to retry.
   - `ready` — structurally clean; still require visual inspection before claiming visual acceptance.
4. Resume only the unresolved stages using the fresh `revision` from step 1.
5. Remember that `wait({})` only reflects runs in the current server process. After a full app restart, rely on `review_project`, `get_page`, `get_layer` and `get_texts` to reconstruct state from the `.khr` file.

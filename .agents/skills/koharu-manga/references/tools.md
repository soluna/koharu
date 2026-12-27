# Koharu MCP recipes

The examples show arguments. Replace placeholders with values read from the live project. The revision is a string. IDs from a prior detection or a different project cannot be reused.

## Inspect pages, texts and side-by-side views

- `get_page` and `review_page` take `{"page":"<page>"}`. `get_layer` takes `{"layer":"<block>"}` and returns full attributes, cleanup and mask details.
- `review_project` summarizes readiness across the project (or a subset via `"pages": ["<page>"]`). Set `"only_flagged": true` to list unfinished or problematic pages, including partial translations. This omits `fresh` and `ready` pages. The `totals` cover all selected pages.

```json
{
  "pages": ["<page-a>", "<page-b>"],
  "only_flagged": true
}
```

- `get_texts` searches visible story text across pages. Filter by `"pages"`, case-insensitive substring `"query"`, or `"untranslated": true`.

```json
{
  "query": "アビドス",
  "untranslated": false
}
```

Use `view` with page coordinates. Omit `region` for the whole page. Keep a margin of surrounding art. The JPEG scales to 1280 pixels on its long side after cropping. Use the same `expected_revision` for comparable views.

```json
{
  "page": "<page>",
  "mode": "compare",
  "region": {"x": 70, "y": 200, "width": 150, "height": 190},
  "expected_revision": "<revision>"
}
```

- `"original"` shows the scan.
- `{"mask":"<block>"}` overlays the stored glyph mask in pink on that scan, even when the mask is disabled. Confirm that the selected block belongs to this page.
- `"unlettered"` hides editable text but retains visible repairs. Printed source lettering still appears where the scan has not been cleaned.
- `"rendered"` shows the current composite and is the default.
- `"compare"` stitches `[original | unlettered | rendered]` horizontally with thin gray dividers over the same crop.

`review_page` returns a revision, block IDs, `role` (`"text"` or `"sfx"`), mask bounds, visibility, lock and cleanup information, `recognized`, `translated`, translation measurements, `uncovered` characters when glyphs are missing, and potential overlaps. Inspect `cleanup_without_translation` for erased source, `translation_without_cleanup` for double lettering, `disabled_mask` for exposed repairs, `missing_glyphs` for font coverage gaps, and `outside_page` or `overflow` for clipping. Empty OCR is reported as `"recognized": false` rather than inside `flags`, and automated translation silently skips blocks with blank source text, so inspect those blocks before assuming translation covered them. A clean plate may intentionally have no translation. Rotated text may have intersecting line boxes without intersecting glyphs. Verify in the image. An empty detection list says nothing about undiscovered text.

### Check lettering seen on the original

Mark a point inside each piece of lettering you read in `view` with `mode: "original"`. Convert the JPEG positions to page pixels using the page dimensions from `get_page`, accounting for any crop. Pass the marks to `review_page` at the same revision.

```json
{
  "page": "<page>",
  "expected_revision": "<revision>",
  "scan_points": [
    {"x": 435, "y": 128, "role": "text", "require_mask": true},
    {"x": 182, "y": 516, "role": "sfx"}
  ]
}
```

`scan_checks` follows input order. Each entry reports the point, the IDs of all enclosing source frames and an `issue`. A null issue means one frame matched the expected role. Inspect `missing_block` for a missed or misaligned frame, `multiple_blocks` for overlapping frames and `role_mismatch` for dialogue confused with sound effects. Several points can check different parts of one large effect. For a stroke that should disappear, place a point on its ink and set `require_mask: true`. Check detached punctuation, a short first character or a line at the edge of a balloon separately. Once a single source frame matches the role, `mask_gap` flags a disabled or subtractive mask or a raw mask value below 255 at that page pixel. Widening the source frame alone leaves a gap in the mask. Omit this option for spaces, preserved lettering and annotated sound effects. A hit only checks the chosen point. Verify OCR, the clean plate and the final translation separately.

Issues set `state` to `needs_review` for this call only. These marks never change the project or exclude blocks from a later run. Inspect the original and the mask, correct the role or record an explicit disposition with `edit`, then repeat the check and refresh the plan before cleaning. Keep unresolved blocks out of the target.

## Account for each block

Use `review_page` to check `disposition`. A visible block needs recognition or replacement until it is accounted for. A hidden block needs review unless it has an explicit preserve decision. `get_texts(untranslated=true)` is a raw text search and includes deliberate originals.

Record editorial decisions using an `edit` with the current `expected_revision`. The following example keeps the original visible.

```json
{
  "label": "Preserve title lettering",
  "expected_revision": "<revision>",
  "ops": [
    {"op":"set_attribute","layer":"<block>","namespace":"koharu","key":"disposition","value":"preserve"}
  ]
}
```

- Use `"preserve"` for an intentional original. The project's `keep-original` policy accounts for untouched SFX automatically.
- To annotate, add a separate visible text layer in safe space and bind it to the original in one edit. Use the preview first, then repeat both ops without `preview_page` on the reviewed revision. An existing text layer ID can also be linked. A hidden, deleted, clipped or unreadable note requires review. Inspect any overlaps against the artwork.

```json
{
  "label": "Annotate the sound effect",
  "expected_revision": "<revision>",
  "preview_page": "<page>",
  "ops": [
    {"op":"add_layer","page":"<page>","index":0,"id":"$note","layer":{"kind":"text","content":"Rumble","frame":{"box":{"bounds":{"x":40,"y":20,"width":140,"height":60}}}}},
    {"op":"set_attribute","layer":"<block>","namespace":"koharu","key":"disposition","value":{"annotate":"$note"}}
  ]
}
```

Use coordinates, stacking order and wording chosen for the actual page.

- Use `"review"` to hold an uncertain region. Clear a decision with `null` once resolved. Never mark a block preserved just to clear the queue.
- Automatic block processing skips explicit decisions. Manual editing remains available. `original_modified` indicates a replacement or repair on a retained original. Inspect the artwork before removing any edits.
- `replaced` requires visible lettering and a repair covering the source mask. A disabled, misplaced, transparent or incomplete repair requires visual review. A successful targeted `inpaint` can show a previously hidden repair under a new translation. A text-only edit leaves the artwork alone.

## Continue an unfinished chapter

Call `wait` with `{}` and `review_project` with `{"plan":true}`. Optional `pages` limits the plan. Keep `only_flagged` off. The plan on each page groups block IDs under `recognize`, `translate`, `inpaint`, `annotate`, `review`, and `skip` by reason. For `detect:true` inspect the scan and use the page ID. Use `edit` for a note and inspect review items individually.

```json
{
  "resume": true,
  "target": {"blocks": ["<id-from-plan.inpaint>"]},
  "stages": ["inpaint"],
  "expected_revision": "<plan-revision>"
}
```

Use one stage per run. Check `failed` and `conflicts` in `wait` and read a new plan after the run ends. Recheck unchanged targets manually before another attempt. A stale revision, active run or ineligible target rejects the entire request. Do not retry with the guard removed.

For `text_check:"no_detections"` inspect the original. After confirming the absence of text, submit `{"op":"set_text_check","page":"<page>","result":"no_text"}` in a revision-checked edit. A null result clears that decision. Adding a text layer or replacing the scan also clears it.

## Explicit processing and rebuilds

For a new page requiring font and SFX identification, call `run` with just these stages.

```json
{
  "target": {"pages": ["<page>"]},
  "stages": ["detect", "recognize"],
  "overrides": {"detector_style": true, "detector_onomatopoeia": true},
  "expected_revision": "<revision>"
}
```

A returned run ID is a receipt. Convert the ID to a number for `wait`, e.g. `{"run":0}` for run zero. Repeat until `ended`. Each response contains the history so far. Check all `failed` events and the final outcome. A page failure can coexist with `done`. Call `wait` with `{}` (omitting `run`) after an interruption or context compaction to get a non-blocking summary of this project’s runs (`active`, `steps`, `started`, `finished`, `failed`, `outcome`) plus `project_id` and the current `revision`. A run ID from another project is rejected. Re-read the project after each run. Retry only unresolved work. `stop` affects every queued and running job. Completed edits persist.

Translate a page's selected dialogue together. Automated translation deletes any existing translation and hides cleanup when the model returns the source text unchanged, so exclude protected or hand-lettered blocks from `target` before running `translate` rather than checking afterward. The target below is an example.

```json
{
  "target": {"blocks": ["<a>", "<b>"]},
  "stages": ["translate"],
  "overrides": {"translator_target": "zh-Hans"},
  "expected_revision": "<fresh-revision>"
}
```

After review, clean only accepted replacements.

```json
{
  "target": {"blocks": ["<a>"]},
  "stages": ["inpaint"],
  "expected_revision": "<fresh-revision>"
}
```

A combined translate and inpaint run limits cleanup to replacements from that turn. Use separate runs when you need to inspect translations first. A forced inpainter choice still allows flat fills and interpolation. A painted area needs a real byte mask, not a bounding rectangle. Never invent pixels. LaMa ignores prompts. Run overrides replace the specified settings for one run, including the entire translator instructions field.

## Preview, edit, relayout and recovery

- Send `expected_revision` on every operation that accepts it. The guard on `run` is checked at queue time. Check again after completion. On conflict, inspect what changed and rebuild the plan. Avoid competing writers. Profile saves are separate from the scene history. Preserve all unrelated profile fields and reread before saving.
- Use `edit` with `update_layer` and `source.content` for OCR. Use `set_text` for a block's translation. Preserve rich text using `set_rich_text` when needed. Group related edits in one transaction. Add `"preview_page": "<page>"` to run the edit trial without writing or advancing the revision and receive the resulting `review_page` payload (`"preview": true`).

```json
{
  "label": "Translate dialogue",
  "expected_revision": "<revision>",
  "preview_page": "<page>",
  "ops": [
    {"op":"set_text","layer":"<block>","text":"今天怎么了？"},
    {"op":"update_layer","layer":"<block>","patch":{"translation":{"language":"zh-Hans"}}}
  ]
}
```

- Use `relayout` to re-run placement on explicit blocks or pages as one undo step without changing text or calling any model. Prefer `{"blocks": [...]}` when other blocks on the page have manual layouts.

```json
{
  "target": {"blocks": ["<a>", "<b>"]},
  "expected_revision": "<revision>"
}
```

- Before edits keep the original values for recovery. If cleanup cannot be completed, restore a readable state and report the region. For a newly created replacement block with no other desired content, hiding the block can reveal the original while retaining the new data. Verify using `view` with `"mode": "compare"`. Do not hide existing authored layers indiscriminately. A failed edit is atomic, a sequence of tool calls is not.
- A changed OCR string does not trigger retranslation. A changed translation does not trigger new inpainting. Use only the missing stage. After substantial rewording recheck the neighboring blocks and rerun `relayout` on the affected blocks.

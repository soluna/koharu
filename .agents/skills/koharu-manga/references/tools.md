# Koharu MCP recipes

The examples show arguments. Replace placeholders with values read from the live project. The revision is a string. IDs from a prior detection or a different project cannot be reused.

## Inspect pages, texts and side-by-side views

- `get_page` and `review_page` take `{"page":"<page>"}`. `get_layer` takes `{"layer":"<block>"}` and returns full attributes, cleanup and mask details.
- `review_project` summarizes readiness across the project (or a subset via `"pages": ["<page>"]`). Set `"only_flagged": true` to omit clean pages while keeping project-wide `totals`.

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

## Run, wait and recover

For a new page requiring font and SFX identification, call `run` with just these stages.

```json
{
  "target": {"pages": ["<page>"]},
  "stages": ["detect", "recognize"],
  "overrides": {"detector_style": true, "detector_onomatopoeia": true},
  "expected_revision": "<revision>"
}
```

A returned run ID is a receipt. Convert the ID to a number for `wait`, e.g. `{"run":0}` for run zero. Repeat until `ended`. Each response contains the history so far. Check all `failed` events and the final outcome. A page failure can coexist with `done`. Call `wait` with `{}` (omitting `run`) after an interruption or context compaction to get a non-blocking summary of every run (`active`, `steps`, `started`, `finished`, `failed`, `outcome`) plus the current `revision`. Re-read the project after each run. Retry only unresolved work. `stop` affects every queued and running job. Completed edits persist.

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

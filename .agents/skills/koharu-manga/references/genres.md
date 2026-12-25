# Genre playbooks

Use the matching format as a starting point, then adjust from the actual pages and user instructions.

## 1. B&W Japanese manga (tankōbon / magazine)

- **Reading order:** Right-to-left columns and panels. Confirm double-page spreads before running translation.
- **Detection:** Enable `detector_style: true` when matching original font families (dialogue antique vs mincho, gothic shouts, rounded thoughts). Keep `detector_onomatopoeia: true` when inventorying SFX even if the book policy keeps original SFX.
- **Screen tones & hatching:** Check `unlettered` and `compare` crops closely whenever text sits over screentone or speed lines. Flat fills will smear dot grids; hold or use a targeted inpainter when separation breaks patterns.
- **Typography:** Vertical CJK inside speech balloons, horizontal only for intentional horizontal inserts or Latin targets. Preserve heavy-weight emphasis for shouts and small side remarks. Watch tiny furigana or margin notes missed by detection.
- **Defaults:** Preserve decorative SFX unless asked to redraw them; keep small side annotations in safe white margin only when meaning matters to the scene.

## 2. Full-color 4-koma & gag manga

- **Reading order:** Usually top-to-bottom within a single column (or two columns right-to-left). Check top title banners and panel headers separately from dialogue.
- **Detection:** Small character name tags, colored interjections (e.g., red/orange exclamations beside bubbles), and outlined SFX are frequently missed or merged. Audit `whole-original` independently before finalizing.
- **Backgrounds:** Speech bubbles are usually clean flat white — verify with `compare` that masks do not touch colored borders, polka-dot panel backgrounds or hair/accessories overlapping the bubble edge.
- **Typography:** After agent-authored `set_text` edits, run `relayout` on the translated dialogue blocks so vertical Chinese centers inside each bubble rather than staying `start`-aligned against the right edge. Preserve colorful stylized titles and copyright footers unless explicitly requested.

## 3. Vertical long-strip webtoon / manhwa / manhua

- **Reading order:** Top-to-bottom continuously across split pages. Confirm gutter splits did not slice a bubble across two pages before editing.
- **Detection:** Gradient and glowing backgrounds are common; verify smooth transitions beyond text edges in `unlettered` and `compare` crops.
- **Typography:** Prefer horizontal layout for Korean/Chinese webtoons unless the source balloon is strictly vertical. Keep comfortable margins and readable mobile sizes; avoid crowding narrow vertical bubbles with overly literal long phrases.
- **Export:** Remember Koharu joins strips on export; confirm final page count and order match the intended strip layout rather than raw split count.

## 4. Left-to-right / Western comics

- **Reading order:** Left-to-right, top-to-bottom. Verify detection ordering on diagonal or staggered panels before translating.
- **Detection & OCR:** Keep horizontal direction. Watch uppercase hand-lettered fonts and hyphenated line breaks when reviewing OCR via `get_texts`.
- **Typography:** Keep horizontal centered dialogue, preserve bold/italic emphasis via `set_rich_text` when present in the original, and avoid vertical layout for non-CJK targets. Check balloon fills for slight paper tint or gradients rather than assuming pure white.

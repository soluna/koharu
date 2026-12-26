'use client'

import {
  commands,
  type Anchor,
  type Bounds,
  type Change,
  type CharStyle,
  type Face,
  type Kernel,
  type Layer,
  type LayerId,
  type Op,
  type Page,
  type PageId,
  type PathFit,
  type Projection,
  type Text,
  type TextStyle,
  type Value,
} from '@koharu/ipc/protocol'

import {
  isBlockLayer,
  isTextLayer,
  letteringOf,
  plainText,
  removableLayers,
  type BlockLayer,
  type Move,
  type Part,
} from './document'
import { endPreview, preview } from './preview'
import type { Faces } from './styles'

/** The panels' edits, each one undo step through the scene's own `edit`, labelled by a key the
 * History panel translates. */

async function edit(label: string, ops: Op[]): Promise<Change> {
  await endPreview()
  return commands.edit({ label, ops })
}

/** Shows, hides, or fades layers. */
export function setVisibility(
  layers: LayerId[],
  visible: boolean | null,
  opacity: number | null,
): Promise<Change> {
  const patch: { [key in string]: Value } = {}
  if (visible !== null) patch.visible = visible
  if (opacity !== null) patch.opacity = opacity
  return edit(
    'set_visibility',
    layers.map((layer) => ({ op: 'update_layer', layer, patch })),
  )
}

/** Shows or hides a block's part: a hidden mask stops limiting the clean-up, and a hidden clean-up
 * shows the original. */
export function setPartVisibility(block: LayerId, part: Part, visible: boolean): Promise<Change> {
  return edit('set_visibility', [
    { op: 'update_layer', layer: block, patch: { [part]: { visible } } },
  ])
}

export function setLocked(layers: LayerId[], locked: boolean): Promise<Change> {
  return edit(
    'set_locked',
    layers.map((layer) => ({ op: 'update_layer', layer, patch: { locked } })),
  )
}

export function deleteLayers(layers: LayerId[]): Promise<Change> {
  return edit(
    'delete_layers',
    layers.map((layer) => ({ op: 'remove_layer', layer })),
  )
}

/** What Delete does when the page has the keys: deletes the selected layers with those inside
 * them, leaving the locked ones, since the scene refuses a whole edit that removes one. A block's
 * selected part goes only with its block; the eraser clears a clean-up, and hiding a mask stops it
 * limiting the clean-up. */
export async function deleteSelection(selected: LayerId[], layers: Layer[]): Promise<void> {
  const removable = removableLayers(layers, selected)
  if (removable.length) await deleteLayers(removable)
}

/** Moves layers in one undo step, each under its parent, or to the page's top level, at its
 * index counted after it's taken out, in order, as a drop in the Layers panel places them. */
export function moveLayers(moves: Move[]): Promise<Change> {
  return edit(
    'move_layer',
    moves.map(({ layer, parent, index }) => ({ op: 'move_layer', layer, parent, index })),
  )
}

/** A text layer's text, or a block's translation. */
export function setText(layer: LayerId, text: string): Promise<Change> {
  return edit('set_text', [{ op: 'set_text', layer, text }])
}

/** A block's source text, as OCR would have read it. */
export function setSourceText(layer: LayerId, text: string): Promise<Change> {
  return edit('set_source_text', [sourceText(layer, text)])
}

function sourceText(layer: LayerId, text: string): Op {
  return { op: 'update_layer', layer, patch: { source: { content: text } } }
}

/** Rewords texts in one step, on whatever pages: a block's source, what a text draws, or both. */
export function replaceText(
  texts: { layer: LayerId; source?: string; lettering?: string }[],
): Promise<Change> {
  return edit(
    'replace_text',
    texts.flatMap(({ layer, source, lettering }): Op[] => [
      ...(source === undefined ? [] : [sourceText(layer, source)]),
      ...(lettering === undefined ? [] : [{ op: 'set_text' as const, layer, text: lettering }]),
    ]),
  )
}

/** The ops merging `style`, a `TextStyle` patch, into each layer's lettering: a text's own style,
 * and a block's translation's, which is what it draws; with `marks`, the characters marked with a
 * value it sets drop it. */
function restyled(layers: Layer[], style: TextStyle, marks: boolean): Op[] {
  const keys = Object.keys(style.chars ?? {}) as (keyof CharStyle)[]
  return layers
    .filter((layer) => isTextLayer(layer) || isBlockLayer(layer))
    .flatMap((layer): Op[] => {
      const patch: Value = isBlockLayer(layer) ? { translation: { style } } : { style }
      const restyle: Op = { op: 'update_layer', layer: layer.id, patch }
      const spans = letteringOf(layer)?.content ?? []
      const marked = spans.some((span) => keys.some((key) => span.attributes?.[key] != null))
      if (!marks || !marked) return [restyle]
      const unmarked = spans.map(({ attributes, ...span }) => ({
        ...span,
        attributes: Object.fromEntries(
          Object.entries(attributes ?? {}).filter(
            ([key]) => !keys.includes(key as keyof CharStyle),
          ),
        ),
      }))
      return [restyle, { op: 'set_rich_text', layer: layer.id, spans: unmarked }]
    })
}

/** Merges `style` into each layer's lettering. A character value it sets is every character's, as
 * Photoshop styles a selected type layer, so the characters marked with their own drop it. A size
 * it sets is the size the text draws at, as in Photoshop and Clip Studio Paint, so a frame that
 * shrinks or grows its text stops fitting it, in the same step. */
export function setStyle(layers: Layer[], style: TextStyle): Promise<Change> {
  return edit('set_style', styled(layers, style))
}

/** Shows the page as `setStyle` would leave it, while a value of `style` is still being chosen. */
export function previewStyle(layers: Layer[], style: TextStyle): Promise<void> {
  return preview({ label: 'set_style', ops: styled(layers, style) })
}

/** The ops of `setStyle`. */
function styled(layers: Layer[], style: TextStyle): Op[] {
  const sized = style.chars?.size != null
  return [...restyled(layers, style, true), ...(sized ? refitted(layers, 'none') : [])]
}

/** Redefines this project's `kernel` in `script` as `face`, as Google Docs' Update 'Heading 1' to
 * match does: every text of that style takes it, and `layers`, which it was taken from, drop their
 * own font, weight, and italic, so they follow it. Their marked characters keep theirs. */
export function updateStyle(
  layers: Layer[],
  kernel: Kernel,
  script: string,
  face: Face,
): Promise<Change> {
  const own = { chars: { family: null, weight: null, italic: null } }
  return edit('update_style', [
    { op: 'update_meta', patch: { styles: { [kernel]: { [script]: face } } } },
    ...restyled(layers, own, false),
  ])
}

/** Replaces this project's styles with `styles`, Preferences', as Google Docs' Use my default
 * styles does. */
export function applyDefaultStyles(styles: Faces): Promise<Change> {
  return edit('use_default_styles', [
    { op: 'update_meta', patch: { styles: null } },
    { op: 'update_meta', patch: { styles } },
  ])
}

/** The ops of `setFit`. */
function refitted(layers: Layer[], fit: PathFit): Op[] {
  return layers.flatMap((layer): Op[] => {
    const frame = letteringOf(layer)?.frame
    if (typeof frame !== 'object' || (fit === 'none' && frame.box?.fit === 'grow')) return []
    const patch = { frame: { [frame.box ? 'box' : 'path']: { fit } } }
    return [
      {
        op: 'update_layer',
        layer: layer.id,
        patch: isBlockLayer(layer) ? { translation: patch } : patch,
      },
    ]
  })
}

/** Sets the fit of each layer's own frame, a box or a path: a text's, or a block's translation's.
 * Point text has no frame to fit, and a growing box draws its text at the set size already, so
 * `none` leaves it growing. */
export function setFit(layers: Layer[], fit: PathFit): Promise<Change> {
  return edit('update_layer', refitted(layers, fit))
}

/** Merges `patch`, a JSON Merge Patch, into each layer's lettering in one step: a text's own
 * values, a block's translation's. */
export function updateLettering(
  layers: Layer[],
  patch: { [key in string]: Value },
): Promise<Change> {
  return edit(
    'update_layer',
    layers.map((layer) => ({
      op: 'update_layer',
      layer: layer.id,
      patch: isBlockLayer(layer) ? { translation: patch } : patch,
    })),
  )
}

export function deletePages(pages: PageId[]): Promise<Change> {
  return edit(
    'delete_pages',
    pages.map((page) => ({ op: 'remove_page', page })),
  )
}

/** Moves a page to `index`, counted after it's taken out. */
export function movePage(page: PageId, index: number): Promise<Change> {
  return edit('move_page', [{ op: 'move_page', page, index }])
}

/** Updates frame properties (`fit`, `anchor`, and `inset` on path frames) in one undo step. */
export function setFrame(
  layers: Layer[],
  patch: { fit?: PathFit; anchor?: Anchor; inset?: number },
): Promise<Change> {
  return edit(
    'set_frame',
    layers.flatMap((layer): Op[] => {
      const frame = letteringOf(layer)?.frame
      if (typeof frame !== 'object') return []
      const kind = frame.box ? 'box' : 'path'
      const inner: { [key in string]: Value } = {}
      if (patch.fit !== undefined && !(patch.fit === 'none' && frame.box?.fit === 'grow')) {
        inner.fit = patch.fit
      }
      if (patch.anchor !== undefined) inner.anchor = patch.anchor
      if (patch.inset !== undefined && kind === 'path') {
        inner.inset = Math.max(0, Math.min(3, patch.inset))
      }
      if (Object.keys(inner).length === 0) return []
      const framePatch = { frame: { [kind]: inner } }
      return [
        {
          op: 'update_layer',
          layer: layer.id,
          patch: isBlockLayer(layer) ? { translation: framePatch } : framePatch,
        },
      ]
    }),
  )
}

type Matrix3 = [[number, number, number], [number, number, number], [number, number, number]]

const IDENTITY_MATRIX: Matrix3 = [
  [1, 0, 0],
  [0, 1, 0],
  [0, 0, 1],
]

/** Normalizes a 2-row affine or 3-row projective `Projection` into a 3×3 matrix. */
function toMatrix3(projection: Projection | null | undefined): Matrix3 {
  if (!projection || projection.length < 2) return IDENTITY_MATRIX
  const r0 = projection[0] ?? [1, 0, 0]
  const r1 = projection[1] ?? [0, 1, 0]
  const r2 = projection[2] ?? [0, 0, 1]
  return [
    [r0[0], r0[1], r0[2]],
    [r1[0], r1[1], r1[2]],
    [r2[0], r2[1], r2[2]],
  ]
}

/** Converts a 3×3 matrix back to canonical `Projection` form: 2 rows for affine, 3 for perspective. */
function fromMatrix3(matrix: Matrix3): Projection {
  const [r0, r1, r2] = matrix
  const isAffine = Math.abs(r2[0]) < 1e-12 && Math.abs(r2[1]) < 1e-12
  if (isAffine) {
    const scale = r2[2] === 0 ? 1 : r2[2]
    return [
      [r0[0] / scale, r0[1] / scale, r0[2] / scale],
      [r1[0] / scale, r1[1] / scale, r1[2] / scale],
    ]
  }
  const scale = r2[2] === 0 ? 1 : Math.abs(r2[2])
  return [
    [r0[0] / scale, r0[1] / scale, r0[2] / scale],
    [r1[0] / scale, r1[1] / scale, r1[2] / scale],
    [r2[0] / scale, r2[1] / scale, r2[2] / scale],
  ]
}

function mulMatrix3(left: Matrix3, right: Matrix3): Matrix3 {
  const out: Matrix3 = [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
  ]
  for (let row = 0; row < 3; row += 1) {
    for (let col = 0; col < 3; col += 1) {
      out[row]![col] =
        left[row]![0] * right[0][col] +
        left[row]![1] * right[1][col] +
        left[row]![2] * right[2][col]
    }
  }
  return out
}

function projectPoint(matrix: Matrix3, x: number, y: number): { x: number; y: number } | null {
  const w = matrix[2][0] * x + matrix[2][1] * y + matrix[2][2]
  if (w <= Number.EPSILON) return null
  return {
    x: (matrix[0][0] * x + matrix[0][1] * y + matrix[0][2]) / w,
    y: (matrix[1][0] * x + matrix[1][1] * y + matrix[1][2]) / w,
  }
}

/** Bounding box of `text`'s frame in its own coordinates; `null` for point text or empty path. */
export function frameBounds(text: Text | null | undefined): Bounds | null {
  const frame = text?.frame
  if (!frame || typeof frame !== 'object') return null
  if (frame.box) return frame.box.bounds
  if (frame.path) return svgPathBounds(frame.path.path)
  return null
}

/** Bounding box of `text`'s frame after applying its `transform`, in page coordinates. */
export function pageBoundsOf(text: Text | null | undefined): Bounds | null {
  const local = frameBounds(text)
  if (!local) return null
  const matrix = toMatrix3(text?.transform)
  const corners: [number, number][] = [
    [local.x, local.y],
    [local.x + local.width, local.y],
    [local.x, local.y + local.height],
    [local.x + local.width, local.y + local.height],
  ]
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity
  for (const [x, y] of corners) {
    const mapped = projectPoint(matrix, x, y)
    if (!mapped) return null
    if (mapped.x < minX) minX = mapped.x
    if (mapped.y < minY) minY = mapped.y
    if (mapped.x > maxX) maxX = mapped.x
    if (mapped.y > maxY) maxY = mapped.y
  }
  return { x: minX, y: minY, width: maxX - minX, height: maxY - minY }
}

/** Current rotation angle in radians around the frame center, handling both affine and projective maps. */
function angleRadiansOf(text: Text | null | undefined): number {
  const matrix = toMatrix3(text?.transform)
  const local = frameBounds(text)
  const cx = local ? local.x + local.width / 2 : 0
  const cy = local ? local.y + local.height / 2 : 0
  const origin = projectPoint(matrix, cx, cy)
  const alongX = projectPoint(matrix, cx + 1, cy)
  if (origin && alongX) {
    return Math.atan2(alongX.y - origin.y, alongX.x - origin.x)
  }
  const scale = matrix[2][2] === 0 ? 1 : matrix[2][2]
  return Math.atan2(matrix[1][0] / scale, matrix[0][0] / scale)
}

/** Current rotation angle of `text` in degrees within `[-180, 180]`, rounded to 0.1°. */
export function rotationOf(text: Text | null | undefined): number {
  const deg = (angleRadiansOf(text) * 180) / Math.PI
  return Math.round(deg * 10) / 10
}

/** Rotates each layer's text around its frame center in page space to `degrees` in one undo step,
 * preserving skew and perspective components on 3×3 projective transforms. */
export function setRotation(layers: Layer[], degrees: number): Promise<Change> {
  const clamped = Math.max(-180, Math.min(180, degrees))
  const target = (clamped * Math.PI) / 180
  return edit(
    'rotate_text',
    layers
      .filter((layer) => isTextLayer(layer) || isBlockLayer(layer))
      .map((layer): Op => {
        const text = letteringOf(layer)
        const matrix = toMatrix3(text?.transform)
        const local = frameBounds(text)
        const cx = local ? local.x + local.width / 2 : 0
        const cy = local ? local.y + local.height / 2 : 0
        const center = projectPoint(matrix, cx, cy) ?? { x: cx, y: cy }
        const delta = target - angleRadiansOf(text)
        const cos = Math.cos(delta)
        const sin = Math.sin(delta)
        const toOrigin: Matrix3 = [
          [1, 0, -center.x],
          [0, 1, -center.y],
          [0, 0, 1],
        ]
        const rotate: Matrix3 = [
          [cos, -sin, 0],
          [sin, cos, 0],
          [0, 0, 1],
        ]
        const back: Matrix3 = [
          [1, 0, center.x],
          [0, 1, center.y],
          [0, 0, 1],
        ]
        const transform = fromMatrix3(
          mulMatrix3(back, mulMatrix3(rotate, mulMatrix3(toOrigin, matrix))),
        )
        return {
          op: 'update_layer',
          layer: layer.id,
          patch: isBlockLayer(layer) ? { translation: { transform } } : { transform },
        }
      }),
  )
}

/** Whether a block layer is currently showing the original artwork instead of its translation. */
export function isKeepOriginal(layer: BlockLayer): boolean {
  return !layer.visible || layer.attributes.koharu?.disposition === 'preserve'
}

/** Toggles Keep Original on a block layer while preserving `translation` and `cleanup` data. */
export function toggleKeepOriginal(layer: BlockLayer, keepOriginal: boolean): Promise<Change> {
  const decision = layer.attributes.koharu?.disposition
  const ops: Op[] = []
  if (keepOriginal ? decision == null : decision === 'preserve') {
    ops.push({
      op: 'set_attribute',
      layer: layer.id,
      namespace: 'koharu',
      key: 'disposition',
      value: keepOriginal ? 'preserve' : null,
    })
  }
  // Leave the mask, repair and any independent annotation decision intact.
  if (layer.visible === keepOriginal) {
    ops.push({ op: 'update_layer', layer: layer.id, patch: { visible: !keepOriginal } })
  }
  return edit('keep_original', ops)
}

export type StyleScope = 'font' | 'direction' | 'spacing' | 'all'

function stripCharMarks(layer: Layer, keys: (keyof CharStyle)[]): Op | null {
  if (keys.length === 0) return null
  const spans = letteringOf(layer)?.content ?? []
  const marked = spans.some((span) => keys.some((key) => span.attributes?.[key] != null))
  if (!marked) return null
  const unmarked = spans.map(({ attributes, ...span }) => ({
    ...span,
    attributes: Object.fromEntries(
      Object.entries(attributes ?? {}).filter(([key]) => !keys.includes(key as keyof CharStyle)),
    ),
  }))
  return { op: 'set_rich_text', layer: layer.id, spans: unmarked }
}

/** Copies the selected scope of `sourceLayer`'s style onto every other visible, unlocked text or
 * translated block layer on `page` in a single undo step. */
export function applyStyleToPage(
  page: Page,
  sourceLayer: Layer,
  scope: StyleScope,
): Promise<Change> | null {
  const source = letteringOf(sourceLayer)
  if (!source) return null
  const baseChars = source.style?.chars ?? {}
  const firstAttrs = source.content?.find((span) => span.insert.length > 0)?.attributes ?? {}
  const charVal = <K extends keyof CharStyle>(key: K) => firstAttrs[key] ?? baseChars[key] ?? null

  const inner: { [key in string]: Value } = {}
  const stylePatch: { [key in string]: Value } = {}
  const charsPatch: { [key in string]: Value } = {}
  const charKeys: (keyof CharStyle)[] = []

  if (scope === 'font' || scope === 'all') {
    charsPatch.family = charVal('family')
    charsPatch.weight = charVal('weight')
    charsPatch.italic = charVal('italic')
    charsPatch.size = charVal('size')
    charKeys.push('family', 'weight', 'italic', 'size')
    if (scope === 'all') {
      stylePatch.kernel = source.style?.kernel ?? null
      charsPatch.fill = charVal('fill')
      charsPatch.stroke = charVal('stroke')
      charsPatch.stroke_width = charVal('stroke_width')
      charsPatch.orientation = charVal('orientation')
      charsPatch.emphasis = charVal('emphasis')
      charKeys.push('fill', 'stroke', 'stroke_width', 'orientation', 'emphasis')
    }
  }
  if (scope === 'direction' || scope === 'all') {
    inner.direction = source.direction ?? 'horizontal'
  }
  if (scope === 'spacing' || scope === 'all') {
    stylePatch.align = source.style?.align ?? null
    stylePatch.line_height = source.style?.line_height ?? null
    charsPatch.tracking = charVal('tracking')
    charKeys.push('tracking')
  }
  if (Object.keys(charsPatch).length > 0) {
    stylePatch.chars = charsPatch
  }
  if (Object.keys(stylePatch).length > 0) {
    inner.style = stylePatch
  }

  const ops: Op[] = []
  const visit = (layers: Layer[], locked: boolean, visible: boolean) => {
    for (const layer of layers) {
      const layerLocked = locked || layer.locked
      const layerVisible = visible && layer.visible
      if (layer.id !== sourceLayer.id && !layerLocked && layerVisible) {
        const eligible =
          isTextLayer(layer) || (isBlockLayer(layer) && plainText(layer.translation).trim() !== '')
        if (eligible) {
          const patch: Value = isBlockLayer(layer) ? { translation: inner } : inner
          ops.push({ op: 'update_layer', layer: layer.id, patch })
          const strip = stripCharMarks(layer, charKeys)
          if (strip) ops.push(strip)
        }
      }
      if (layer.children?.length) visit(layer.children, layerLocked, layerVisible)
    }
  }
  visit(page.layers, false, true)
  if (ops.length === 0) return null
  return edit('apply_style_to_page', ops)
}

/** Computes a tight axis-aligned bounding box for SVG path commands emitted by kurbo (`M/L/H/V/C/Q/Z`). */
function svgPathBounds(path: string): Bounds | null {
  const tokens = path.match(/[a-zA-Z]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/g)
  if (!tokens) return null
  let i = 0
  let cmd = ''
  let cx = 0
  let cy = 0
  let sx = 0
  let sy = 0
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity
  const include = (x: number, y: number) => {
    if (x < minX) minX = x
    if (y < minY) minY = y
    if (x > maxX) maxX = x
    if (y > maxY) maxY = y
  }
  const num = () => Number(tokens[i++])
  const isCmd = (tok: string | undefined) => tok !== undefined && /^[a-zA-Z]$/.test(tok)
  while (i < tokens.length) {
    if (isCmd(tokens[i])) cmd = tokens[i++]!
    switch (cmd) {
      case 'M':
        cx = num()
        cy = num()
        sx = cx
        sy = cy
        include(cx, cy)
        cmd = 'L'
        break
      case 'm':
        cx += num()
        cy += num()
        sx = cx
        sy = cy
        include(cx, cy)
        cmd = 'l'
        break
      case 'L':
        cx = num()
        cy = num()
        include(cx, cy)
        break
      case 'l':
        cx += num()
        cy += num()
        include(cx, cy)
        break
      case 'H':
        cx = num()
        include(cx, cy)
        break
      case 'h':
        cx += num()
        include(cx, cy)
        break
      case 'V':
        cy = num()
        include(cx, cy)
        break
      case 'v':
        cy += num()
        include(cx, cy)
        break
      case 'Q':
        include(num(), num())
        cx = num()
        cy = num()
        include(cx, cy)
        break
      case 'q': {
        const qx = cx + num()
        const qy = cy + num()
        include(qx, qy)
        cx += num()
        cy += num()
        include(cx, cy)
        break
      }
      case 'C':
        include(num(), num())
        include(num(), num())
        cx = num()
        cy = num()
        include(cx, cy)
        break
      case 'c': {
        include(cx + num(), cy + num())
        include(cx + num(), cy + num())
        cx += num()
        cy += num()
        include(cx, cy)
        break
      }
      case 'Z':
      case 'z':
        cx = sx
        cy = sy
        cmd = ''
        break
      default:
        i++
        break
    }
  }
  if (!Number.isFinite(minX)) return null
  return { x: minX, y: minY, width: maxX - minX, height: maxY - minY }
}

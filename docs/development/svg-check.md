# SVG blocks in answers

`shell-core::svg_check` decides whether an SVG block in a model's answer may be drawn. It is
pure: no UI framework, no I/O. The checker is not yet wired into chat. When wired, a block it
refuses stays a normal code block. It is the first of two layers; the second is the renderer's
own bounds (no resources folder, no `<image>` fetches, no script engine, bounded raster). The
checker rejects scripts and external references and limits expansion of local references.
The renderer must bound raster and text cost. The source point limit does not bound the
segments a renderer generates for dashed strokes. Before enabling drawing in chat, either
refuse dashed strokes or bound that generated geometry.

```mermaid
flowchart LR
  svg[SVG block source] --> budget[AnswerBudget::check: first two blocks]
  budget --> check[check: allowlist and limits]
  check -->|CheckedSvg| draw[renderer draws it]
  check -->|SvgRefusal| code[stays a code block]
  budget -->|TooManyBlocks| code
```

## The check

`AnswerBudget` checks at most two blocks per answer; a refused block counts, so an answer can't
buy more parses. `check` refuses with a `SvgRefusal`, which names a kind and never any text:

| Rule | Refusal |
|---|---|
| over 256 KiB of source | `TooLarge` |
| not well-formed XML, an undeclared entity | `Malformed` |
| any `<!DOCTYPE`, so no entity declarations | `Doctype` |
| any processing instruction, `<?xml-stylesheet` included | `ProcessingInstruction` |
| root not `svg` in the SVG namespace or none | `RootNotSvg` |
| an element off the list, or in another namespace | `UnlistedElement` |
| an attribute off the list, `on*`, `xml:base`, `marker-*`, `filter` | `UnlistedAttribute` |
| an `href`, `xlink:href` or `url(...)` that isn't `#id` (so no `data:`) | `ExternalReference` |
| an unlisted inline style property, an escape, a comment, an unlisted function or an inherited resource | `UnsafeStyle` |
| object-sized clip paths, masks or pattern tiles (`maskUnits` and `patternUnits` must explicitly say `userSpaceOnUse`) | `BoundingBoxUnits` |
| root without both sides or a `viewBox`; a mask missing either side; an unpaired, invalid or oversized viewport or resource side | `BadSize` |
| a circular reference or a repeated `id` | `Reference` |
| nesting over 32 | `TooDeep` |
| over 5,000 elements | `TooManyElements` |
| over 50,000 shape points | `TooManyPoints` |

The elements are `svg g defs path rect circle ellipse line polyline polygon text tspan
linearGradient radialGradient stop clipPath mask pattern title desc use`. Anything else,
including `script`, `foreignObject`, `animate*`, `set`, `marker`, `filter`, `image`, `a` and
`style` elements, is refused. Inline `style` declarations and presentation attributes share the
same property and value checks. A `fill` or `stroke` URL is allowed only on a leaf shape: a group
or `use` could paint one pattern on many shapes. The checker determines this once per element,
not once per declaration. Explicit `inherit` is refused for those paints, `mask` and `clip-path`.

On `svg`, `use`, `pattern` and `mask`, each supplied width, height and `viewBox` side must be
finite, positive and at most 4096 (`px` allowed on width and height). Masks require both
dimensions: a missing side defaults to 120% of the viewport and can exceed the limit.
Other elements in this group must give both dimensions or neither, so the aspect ratio
can't imply an oversized second side. A root with neither must supply a `viewBox`.

Depth, elements and points are counted on the tree as the renderer expands it: every `href` and
`url(#id)` adds its target's whole content again, one level below the element that refers to it.
Each repeated target counts again, even when its cost is cached. Points count each run of digits
in `d` or `points` and each closepath, two for a line and a conservative eight for each rectangle,
circle or ellipse. Markers are not allowed at all, because a renderer draws one per vertex.

The limits are constants at the top of `svg_check.rs`. The tests hold each at its value and one
over, give each rule a hostile fixture, and pass a plain and a gradient drawing.

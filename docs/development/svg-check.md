# SVG blocks in answers

`shell-core::svg_check` decides whether an SVG block in a model's answer may be drawn. It is
pure: no UI framework, no I/O. Chat runs it off the UI thread before each drawing, while
`DIAGRAM_PICTURES` is on; a block it refuses stays a normal code block. It is the first of two layers; the second is the renderer's
own bounds (no resources folder, no `<image>` fetches, no script engine, bounded raster). The
checker rejects scripts and external references and limits expansion of local references.
It can't bound the drawing's cost: a short dashed line can take seconds and hundreds of
megabytes. So a renderer runs only in a process that can be stopped and capped, never in the
shell.

A picture previews its source and never proves it. The renderer leaves some things out without
a word, and the checker refuses the ones listed below; the source stays the authority.

```mermaid
flowchart LR
  svg[SVG block source] --> count[answer::diagram: the answer's first two]
  count --> check[check: allowlist and limits]
  check -->|CheckedSvg| draw[renderer draws it]
  check -->|SvgRefusal| code[stays a code block]
  count -->|a later one| code
```

## The check

Only an answer's first two finished diagrams (`MAX_BLOCKS_PER_ANSWER`) are ever checked, a Mermaid
flowchart as the SVG `mermaid_svg` writes for it. They count in
the order they are written, across the rows work splits the answer into, since cards ask in the
order they are seen. A refused block counts, so an answer can't buy more checks. `CheckedSvg::title` gives the SVG's own
title on one line, for a screen reader. `check` refuses with a `SvgRefusal`, which names a kind and never any text:

| Rule | Refusal |
|---|---|
| over 256 KiB of source | `TooLarge` |
| not well-formed XML, an undeclared entity | `Malformed` |
| any `<!DOCTYPE`, so no entity declarations | `Doctype` |
| any processing instruction, `<?xml-stylesheet` included | `ProcessingInstruction` |
| root not `svg` in the SVG namespace or none | `RootNotSvg` |
| an element off the list, or in another namespace | `UnlistedElement` |
| an attribute off the list, `on*`, `xml:base`, `marker-*`, `filter`, and `pathLength`, `fr`, `white-space` and `font-variant`, which the renderer ignores or may | `UnlistedAttribute` |
| an `href`, `xlink:href` or `url(...)` that isn't `#id` (so no `data:`) | `ExternalReference` |
| an unlisted inline style property, an escape, a comment, an unlisted function, an inherited resource, or a declaration the renderer's own reader takes otherwise | `UnsafeStyle` |
| object-sized clip paths, masks or pattern tiles (`maskUnits` and `patternUnits` must explicitly say `userSpaceOnUse`); a flat shape stroked by a gradient sized by its box | `BoundingBoxUnits` |
| root without both sides or a `viewBox`; a mask missing either side; an unpaired, invalid or oversized viewport or resource side | `BadSize` |
| a circular reference, a repeated `id`, or a reference to nothing or to a kind it can't use | `Reference` |
| an element where the renderer skips it, such as a `stop` outside a gradient or a group in a clip path | `Misplaced` |
| `opacity`, `clip-path`, `mask`, `transform`, `writing-mode` or `text-rendering` on a `tspan`, or `baseline-shift` on a `text`: the renderer ignores each there | `Ignored` |
| malformed path data, points, lengths, dash list or transform; a number or a path's position past 1,000,000; a negative dash or stroke width; text of no size; a transform that flattens | `BadGeometry` |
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

The renderer draws path data and points up to their first mistake and says nothing, so
`svg_check/geometry.rs` reads those values whole with the renderer's own parsers (`svgtypes`,
and `simplecss` for `style`). Their versions must move together with the renderer's. It reads each
path command once and never expands one: the renderer turns an arc into as many curves as its
radii ask for, and that work belongs in the worker, inside its job.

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

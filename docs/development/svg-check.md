# SVG blocks in answers

`shell-core::svg_check` decides whether an SVG block in a model's answer may be drawn. It is
pure: no UI framework, no I/O. A block it refuses stays a normal code block, with no error shown,
because the model's text is intact. It is the first of two layers; the second is the renderer's
own bounds (no resources folder, no `<image>` fetches, no script engine, bounded raster). Neither
layer covers everything alone: the check stops scripts, references and expansion before the
renderer sees the source, and the renderer bounds raster and text cost.

```mermaid
flowchart LR
  md[settled answer's Markdown] --> find[find_blocks: fence and source ranges]
  find --> budget[AnswerBudget::check: first two blocks]
  budget --> check[check: allowlist and limits]
  check -->|CheckedSvg| draw[renderer draws it]
  check -->|SvgRefusal| code[stays a code block]
  budget -->|TooManyBlocks| code
```

## Finding blocks

`find_blocks` returns each top-level fenced block tagged `svg`, or tagged `xml` whose root after
an optional declaration and comments is `<svg`, as byte ranges: the whole fence and the source
between the fences. It follows CommonMark fences (three or more backticks or tildes, up to three
spaces of indent, a closing run at least as long). A fence inside another code block, a list or a
quote, and an unclosed fence, stay code. Only a settled answer is read; streaming text never
becomes a picture.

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
| a `style` declaration off the property list, an escape, a comment, an unlisted function; a `<style>` sheet with an at-rule or any `url(` | `UnsafeStyle` |
| `clipPath` or `mask` sized by its object (`mask` must say `maskUnits="userSpaceOnUse"`) | `BoundingBoxUnits` |
| root without width and height or a `viewBox`; a width, height or `viewBox` side not a finite number over 0 and at most 4096 (`px` allowed) | `BadSize` |
| a circular reference or a repeated `id` | `Reference` |
| nesting over 32 | `TooDeep` |
| over 5,000 elements | `TooManyElements` |
| over 50,000 path points | `TooManyPoints` |

The elements are `svg g defs path rect circle ellipse line polyline polygon text tspan
linearGradient radialGradient stop clipPath mask pattern title desc use style`. Anything else,
including `script`, `foreignObject`, `animate*`, `set`, `marker`, `filter`, `image` and `a`, is
refused because it isn't listed: the check fails closed. `style` attributes and `<style>` rules go
through the same property list as presentation attributes, so a style can't set what an attribute
can't.

Depth, elements and points are counted on the tree as the renderer expands it: every `href` and
`url(#id)` adds its target's whole content again, one level below the element that refers to it.
A `use` chain, a shared pattern or a mask can't multiply past the limits. `<style>` allows no
`url(` because a selector can attach one reference to every element. Path points count each run
of digits in `d` or `points` and each closepath; every path segment holds at least one, so this
bounds the segments a renderer builds. Markers are not allowed at all, because a renderer draws
one per vertex.

The limits are constants at the top of `svg_check.rs`. The tests hold each at its value and one
over, give each rule a hostile fixture, and pass a plain and a gradient drawing.

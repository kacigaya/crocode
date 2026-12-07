# Icons

## Origin

Status and severity icons for the bot's GitHub review comments. They replace emoji. GitHub comments allow no inline SVG, CSS, or `currentColor`, so every icon is a standalone SVG loaded by `<img>` from the docs site (`web/public/icons/`, published at `https://kacigaya.github.io/crocode/icons/`). The user chose a solid style over an outline style because filled shapes read better at 16 px beside comment text, on both GitHub themes.

## Rules

- Canvas `0 0 16 16`, shown at 16 px next to 14 px text. Live area 1.25 to 14.75.
- Body: one filled keyshape in the status colour, with a 1-unit stroke in the same colour and round joins.
- Glyph: white (`#fff`) strokes, width 1.75, round caps and joins, drawn on top of the body. A dot is a zero-length stroke (`h.01`).
- Keyshapes: circle r 6.25 at (8, 8); octagon with 5.2 sides; rounded triangle from y 2.1 to 13.24.
- Shape encodes level, not colour alone: octagon for Critical, triangle for High, circle for every other icon.
- Colours are fixed hex values, mid-tone so they read on `#ffffff` and `#0d1117`: red `#e5484d`, orange `#f76b15`, amber `#e2a336`, blue `#3b82f6`, green `#10b981`, gray `#8b949e`.

## Pipeline

```js
const head = (title) =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke-linecap="round" stroke-linejoin="round" role="img" aria-label="${title}"><title>${title}</title>`;

function solid(name, { color, body, glyph, half }) {
  const lines = glyph.map((d) => `<path d="${d}"/>`).join("");
  const fill = half
    ? `<path d="${half}" fill="#fff" stroke="none"/><path d="M8 4.75a3.25 3.25 0 1 0 0 6.5" stroke="#fff" stroke-width="1.5"/>`
    : "";
  return `${head(name)}<path d="${body}" fill="${color}" stroke="${color}" stroke-width="1"/><g stroke="#fff" stroke-width="1.75">${lines}</g>${fill}</svg>\n`;
}
```

## Agent logos

`claude.svg`, `codex.svg`, `codex-dark.svg`, and `opencode.svg` are official marks. Never redraw them.

- Claude: the simple-icons `claude` path, in brand colour `#D97757`.
- Codex: the OpenAI mark from developers.openai.com/codex, in black (`codex.svg`) and white (`codex-dark.svg`). The comment selects one with `<picture>` and `prefers-color-scheme`.
- OpenCode: `packages/identity/mark.svg` from the opencode repository. It is a dark tile, so it reads on both themes.

## Decisions

- Baked hex colours, not `currentColor`: `<img>` cannot inherit text colour.
- No cut-outs: the glyph is white over the body, so it stays legible on dark themes where a cut-out would show the dark page.
- Stored review summaries keep their emoji status labels, because the dashboard colours status cells from them (`web/components/review-report.tsx`). `STATUS_ICONS` in `crates/server/src/review.rs` swaps them for icons in the GitHub worker checks table. The GitHub verdict line takes its icon from `Verdict`: the top finding's severity, `medium` for manual review, `passed` when clean.
- Files are published at permanent URLs. Old comments keep pointing at them, so never rename or remove them.

## Neighbors

Render new icons beside `high.svg`, `passed.svg`, and `timeout.svg`.

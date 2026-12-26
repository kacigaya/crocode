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

## Confidence bar

`confidence-0.svg` to `confidence-100.svg`, step 10. The bar shows the agent's confidence score next to the exact number in text. The renderer rounds the score to the nearest 10 to pick a file.

- Canvas `0 0 60 16`, shown at 60 × 16 px.
- Ten cells, 4 × 8, `rx` 1, at x = 1 + 6i, y 4. Gaps 2 units.
- Filled cells take the tier colour of the file's score: amber under 40, blue under 70, green from 70. Empty cells are gray `#8b949e` at opacity .35.

```js
const Tier = (score) => (score < 40 ? "#e2a336" : score < 70 ? "#3b82f6" : "#10b981");

function Bar(score) {
  const title = `confidence ${score} of 100`;
  let cells = "";
  for (let i = 0; i < 10; i++) {
    const on = i < score / 10;
    cells += `<rect x="${1 + i * 6}" y="4" width="4" height="8" rx="1" fill="${on ? Tier(score) : "#8b949e"}"${on ? "" : ' opacity=".35"'}/>`;
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" width="60" height="16" viewBox="0 0 60 16" fill="none" role="img" aria-label="${title}"><title>${title}</title>${cells}</svg>\n`;
}
```

## Agent logos

`claude.svg`, `codex.svg`, `codex-dark.svg`, and `opencode.svg` are official marks. Never redraw them.

- Claude: the simple-icons `claude` path, in brand colour `#D97757`.
- Codex: the OpenAI mark from developers.openai.com/codex, in black (`codex.svg`) and white (`codex-dark.svg`). The comment selects one with `<picture>` and `prefers-color-scheme`.
- OpenCode: `packages/identity/mark.svg` from the opencode repository. It is a dark tile, so it reads on both themes.

## Category icons

`security.svg`, `bug.svg`, `regression.svg`, and `performance.svg` sit before the category word in a finding header. The `other` category has no icon. They follow the Rules above: circle keyshape, white glyph, width 1.75. The body is gray `#8b949e` for all four, so the glyph carries the meaning and the severity icon beside it keeps the only status colour.

Objects: padlock, beetle, turn-back arrow, lightning bolt. Glyph paths, as input to `solid(name, { color: "#8b949e", body: circle, glyph })`:

```json
{
 "security": [
  "M6.1 7.5V6.5a1.9 1.9 0 0 1 3.8 0v1",
  "M5.9 8.7h4.2v1.6H5.9Z"
 ],
 "bug": [
  "M8 6.9a1.6 2.1 0 0 1 0 4.2a1.6 2.1 0 0 1 0-4.2Z",
  "M8 8v2",
  "M5.7 7.9 4.6 7",
  "M5.7 10.1 4.6 11",
  "M10.3 7.9 11.4 7",
  "M10.3 10.1 11.4 11",
  "M7.1 5.7 6.3 4.6",
  "M8.9 5.7 9.7 4.6"
 ],
 "regression": [
  "M10.6 10.6V8.6a2 2 0 0 0-2-2H5.5",
  "M7.1 4.9 5.4 6.6l1.7 1.7"
 ],
 "performance": [
  "M8.9 4.6 6.2 8.3h3.6L7.1 11.4"
 ]
}
```

The padlock body is a closed path that the 1.75 stroke fills solid. The beetle body is a closed ellipse plus a centre line that closes its hole. The beetle has four legs and two antennae: six legs merge at this width.

## Package manager and OSV logos

Official marks. Never redraw them. A finding on a manifest or lockfile shows its package manager logo (`ecosystem` in `crates/server/src/review.rs` maps file names). A finding whose body links to `https://osv.dev/` shows the OSV mark.

- `npm`, `pnpm`, `yarn`, `bun`, `cargo` (the Rust mark), `pypi`, `go`, `rubygems`, `maven`, `nuget`: the simple-icons 15.0.0 path on its `0 0 24 24` canvas, shown at 16 px, filled with the simple-icons brand colour.
- `bun`, `cargo`, and `nuget` are black or dark navy, so each has a white `-dark` twin. `logo` in `review.rs` selects it with `<picture>`, as for Codex. Add new twins to `DARK_TWINS` there.
- `osv.svg`, `osv-dark.svg`: the first six shapes (the "OSV" letters) of `docs/images/osv_logo_light-full.svg` and `osv_logo_dark-full.svg` in google/osv.dev (Apache-2.0), with the viewBox cropped to them. Canvas 1130 × 412, shown at 44 × 16 px with `alt="OSV"`.
- Composer has no logo: its simple-icons path is 40 kB and does not read at 16 px.

## Decisions

- Baked hex colours, not `currentColor`: `<img>` cannot inherit text colour.
- No cut-outs: the glyph is white over the body, so it stays legible on dark themes where a cut-out would show the dark page.
- Stored review summaries keep their emoji status labels, because the dashboard colours status cells from them (`web/components/review-report.tsx`). `STATUS_ICONS` in `crates/server/src/review.rs` swaps them for icons in the GitHub worker checks table. The GitHub verdict line takes its icon from `Verdict`: the top finding's severity, `medium` for manual review, `passed` when clean.
- The user chose a tiered colour bar over a neutral gray bar and a continuous bar. Tier colours reuse the status palette.
- Icons and bars use `align="absmiddle"` on the `<img>`, because GitHub strips CSS and baseline alignment looks raised beside text.
- The `<img>` sets `width` but never `height`. GitHub puts a gray rounded background behind an image that has both. The height comes from the SVG's own `width` and `height`, so every file must keep them.
- Files are published at permanent URLs. Old comments keep pointing at them, so never rename or remove them.

## Neighbors

Render new icons beside `high.svg`, `passed.svg`, and `timeout.svg`.

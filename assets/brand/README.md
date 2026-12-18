# Cueframe Studio artwork

| File | What it is |
|---|---|
| `icon.svg` | The app icon: a dark tile on the macOS icon grid (824 px of 1024, 100 px margin) with teal viewfinder corners around a play triangle drawn as the bars of a voice. Edit this. |
| `icon-small.svg` | The same idea redrawn on a 32 px grid with fewer, thicker strokes, for 16 and 32 px. |
| `logo.svg` | The mark without its tile, beside "Cueframe Studio" set in Fira Sans. Outline the text before print work. |
| `png/` | Rendered sizes 16–1024 and the logo. Studio uses `icon-256.png` as its window icon on Windows and Linux. |
| `Cueframe.icns` | The macOS icon for the app bundle, with the small drawing at 16 and 32 px. |

Run `scripts/render-icons.sh` after changing an SVG; it renders with FFmpeg's librsvg decoder and
builds the `.icns` with macOS `iconutil`. Check `png/icon-16.png` and `png/icon-32.png` by eye: the
corners and the triangle should stay apart at 16 px.

## Provenance

Drawn from scratch for Cueframe Studio in December 2026 as plain SVG: rectangles, arcs and two
gradients in the studio's own palette (`crates/app/src/style.rs`). No stock art, template, font
outline or Voicebox artwork is used. The logo names the font only; Fira Sans is under the SIL Open
Font License and ships with iced. See [Licensing](../../docs/Licensing.md#artwork).

## Shipped branding

Packaged builds take their icons from this folder only. Voicebox's own icons and pictures were
deleted with its UI and nothing of them ships. The voice engine's API calls itself "Cueframe voice
engine" in its title and root message.

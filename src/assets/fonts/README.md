# Fonts

The app renders Burmese text with **Noto Sans Myanmar**, falling back to
**Pyidaungsu** and then the system sans-serif font. The workspace UI uses the
design system typefaces **Albert Sans** (headings), **Lato** (UI copy and
transcript text), **Source Code Pro** (timestamps, sizes, versions) and
**Material Symbols Outlined** for icons.

Included here:

- `NotoSansMyanmar-Burmese.woff2`: Myanmar Unicode subset (U+1000–109F, …)
- `NotoSansMyanmar-Latin.woff2`: Latin subset
- `AlbertSans-600-latin.woff2`: heading weight (600, Latin)
- `Lato-400-latin.woff2`, `Lato-600-latin.woff2`, `Lato-700-latin.woff2`: UI copy weights (Latin)
- `SourceCodePro-400-latin.woff2`, `SourceCodePro-500-latin.woff2`: mono weights (Latin)
- `MaterialSymbolsOutlined-wght.woff2`: variable weight icon font (ligature glyphs)

To replace or add weights, drop `<Family>-<weight>-latin.woff2` files into this
folder, then update the `@font-face` rules at the top of `src/styles.css`
(`src: url("./assets/fonts/<file>")`) to match the file names. Fonts are loaded
from this folder at build time, so no other configuration is needed.

The Latin subsets cover the UI copy; Burmese transcript and heading text falls
back to Noto Sans Myanmar through the font stacks in `src/styles.css`.

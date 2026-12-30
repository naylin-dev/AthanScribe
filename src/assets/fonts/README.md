# Fonts

The app renders Burmese text with **Noto Sans Myanmar**, falling back to
**Pyidaungsu** and then the system sans-serif font.

Included here:

- `NotoSansMyanmar-Burmese.woff2`: Myanmar Unicode subset (U+1000–109F, …)
- `NotoSansMyanmar-Latin.woff2`: Latin subset

To replace or add weights, drop `NotoSansMyanmar-*.woff2` or
`NotoSansMyanmar-*.ttf` files into this folder, then update the `@font-face`
rules at the top of `src/styles.css` (`src: url("./assets/fonts/<file>")`)
to match the file names. Fonts are loaded from this folder at build time, so
no other configuration is needed.

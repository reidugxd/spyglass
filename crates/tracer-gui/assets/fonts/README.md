# Embedded fonts

Both families are licensed under the SIL Open Font License 1.1 (full texts next to the files). Neither
declares a Reserved Font Name, so the subset keeps its name.

| File | Family | Source | Changes |
|---|---|---|---|
| `Iosevka-Regular-subset.ttf` | Iosevka Regular, v34.9.2 | https://github.com/be5invis/Iosevka (`PkgTTF-Iosevka-34.9.2.zip`) | subset with fontTools `pyftsubset`: Basic Latin, Latin-1, Latin Extended-A/B, Greek, Cyrillic, general punctuation, geometric shapes and a few symbols (U+2315/2316/2713/2715/2716); hinting, GSUB/GPOS/GDEF dropped. 11.7 MB -> 101 KB. |
| `AtkinsonHyperlegibleNext-Regular.ttf`, `-Bold.ttf` | Atkinson Hyperlegible Next | https://github.com/googlefonts/atkinson-hyperlegible-next (`fonts/ttf`) | none |

Only these three files are embedded (`include_bytes!` in `src/fonts.rs`).

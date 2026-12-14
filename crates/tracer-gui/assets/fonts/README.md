# Embedded fonts

Atkinson and Iosevka are licensed under the SIL Open Font License 1.1, Phosphor Icons under the MIT license (full texts next to the files). None declares a Reserved Font Name, so the subsets keep their names.

| File | Family | Source | Changes |
|---|---|---|---|
| `Iosevka-Regular-subset.ttf` | Iosevka Regular, v34.9.2 | https://github.com/be5invis/Iosevka (`PkgTTF-Iosevka-34.9.2.zip`) | subset with fontTools `pyftsubset`: Basic Latin, Latin-1, Latin Extended-A/B, Greek, Cyrillic, general punctuation, geometric shapes and a few symbols (U+2315/2316/2713/2715/2716); hinting, GSUB/GPOS/GDEF dropped. 11.7 MB -> 101 KB. |
| `Phosphor-subset.ttf` | Phosphor Icons Regular (MIT, `MIT-Phosphor-Icons.txt`) | https://github.com/phosphor-icons/web (`src/regular/Phosphor.ttf`) | subset with fontTools to the 16 glyphs the window uses (play, stop, puzzle-piece, file, file-plus, eye, pencil-simple, trash, cursor-text, link, key, folder-plus, sliders-horizontal, dot, cpu, question); layout tables dropped. 489 KB -> see BENCHMARKS section 20. |
| `AtkinsonHyperlegibleNext-Regular.ttf`, `-Bold.ttf` | Atkinson Hyperlegible Next | https://github.com/googlefonts/atkinson-hyperlegible-next (`fonts/ttf`) | none |

Only these four files are embedded (`include_bytes!` in `src/fonts.rs`).

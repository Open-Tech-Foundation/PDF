# otf-pdf-write

PDF creation for [otf-pdf](https://github.com/Open-Tech-Foundation/PDF): writes
[2D-Engine](https://github.com/Open-Tech-Foundation/2D-Engine) scenes as PDF
pages. Fonts are subset by [otf-fonts](https://github.com/Open-Tech-Foundation/Fonts)
and embedded with `ToUnicode` and `/ActualText`, so text drawn from shaped,
source-annotated glyph runs extracts back exactly.

Most users depend on the `otf-pdf` facade instead.

Supported processors: x86-64-v3 (with AVX2; build with
`-C target-cpu=x86-64-v3`) and any 64-bit ARM.

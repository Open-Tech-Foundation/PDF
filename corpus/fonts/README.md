# Test fonts

Copied from the Fonts project's `corpus/fonts` (its README gives how each was
made), for the creation tests and examples in `crates/otf-pdf-write/` (`tests/fonts.rs`,
`tests/acceptance.rs`, `tests/create.rs`, `examples/showcase.rs` and others). All
are licensed under the SIL Open Font License 1.1 ([OFL.txt](OFL.txt)).

| File | Format | SHA-256 |
|---|---|---|
| `NotoSansVF-Subset.ttf` | TrueType, variable (`wght` 100–900, `wdth` 62.5–100) | `8568597f48a4ffbf808e9eb2e37cfdb6366aba3763fef37a9fce98b347e72331` |
| `NotoSansJP-Subset.otf` | CID-keyed CFF, CIDs not glyph IDs | `c54483d88ce3f590b98fcf5647d0f3c8e0e6af959f0c14bf42e889f4afc6354c` |
| `NotoSansDevanagari-Subset.ttf` | TrueType, static, Devanagari shaping (layout tables kept); cut from Fonts' pinned `NotoSansDevanagari-Regular.ttf` (`573e525d…`) by its `subset` example with `--layout --text` for the acceptance invoice | `3a22ecb642c0ef42705e8e07a56f81b1a7e6b2e756717d3c6afd3779b2c55832` |
| `Cantarell-VF.otf` | CFF2, variable (`wght` 100–800) | `2b77edbd4fef6bb2683dd25dba4c7ba285ad07d6566291623a4225af789a3aaf` |
| `NotoSansTamil-Regular.ttf` | TrueType, static, Tamil shaping; the file `otf-fonts-bundled` 0.3 bundled, which 0.5 dropped | `0afbc221964b6048c6d771c525be474d21b288a621dce0fafedd695cc5c98e4e` |
| `NotoSansArabic-Regular.ttf` | TrueType, static, Arabic shaping; the file `otf-fonts-bundled` 0.3 bundled, which 0.5 dropped | `7ed3fe069312aceac454f17cf613a30f95271d6ed7ce58005ed4d016bd3823d7` |

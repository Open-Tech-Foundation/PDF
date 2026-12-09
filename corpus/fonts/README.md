# Test fonts

Copied from the Fonts project's `corpus/fonts` (its README gives how each was
made), for the creation tests in `crates/otf-pdf-write/tests/` (`fonts.rs`, `acceptance.rs`). All
are licensed under the SIL Open Font License 1.1 ([OFL.txt](OFL.txt)).

| File | Format | SHA-256 |
|---|---|---|
| `NotoSansVF-Subset.ttf` | TrueType, variable (`wght` 100–900, `wdth` 62.5–100) | `8568597f48a4ffbf808e9eb2e37cfdb6366aba3763fef37a9fce98b347e72331` |
| `NotoSansJP-Subset.otf` | CID-keyed CFF, CIDs not glyph IDs | `c54483d88ce3f590b98fcf5647d0f3c8e0e6af959f0c14bf42e889f4afc6354c` |
| `NotoSansDevanagari-Subset.ttf` | TrueType, static, Devanagari shaping (layout tables kept); cut from Fonts' pinned `NotoSansDevanagari-Regular.ttf` (`573e525d…`) by its `subset` example with `--layout --text` for the acceptance invoice | `3a22ecb642c0ef42705e8e07a56f81b1a7e6b2e756717d3c6afd3779b2c55832` |
| `Cantarell-VF.otf` | CFF2, variable (`wght` 100–800) | `2b77edbd4fef6bb2683dd25dba4c7ba285ad07d6566291623a4225af789a3aaf` |

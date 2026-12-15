# Contribute

Follow [Get started](start.md) to enter the Nix shell. Run `just` for the recipe list. For a change to how a command affects replay, start with a Rust test and check the browser path too.

```sh
just rust-test
just test-wasm
just e2e
```

For the full checks, run `just proofs-cache` once to fetch the Lean cache, then `just verify`. See the [coverage policy](https://github.com/r0whammer/verimap/blob/main/docs/coverage.md) for the production code gates.

## Update this guide

Edit chapters in `guide/src` and register new ones in `SUMMARY.md`. Use relative Markdown links between chapters. Capture the production demo with synthetic data, store screenshots in `guide/src/images` and explain the result in a caption. Check the narrow layout as well.

- `just docs` builds the offline guide. Open `target/guide/index.html`.
- `just docs-check` checks the rendered local links, headings and assets, then builds the kernel and domain API reference with warnings and missing documentation treated as errors. External sites are skipped so the guide check works offline.
- Open `target/doc/verimap_domain/index.html` for the generated domain reference. Document public items with rustdoc, including units and failure conditions where relevant. This gate covers existing and new public API in both crates. Private implementation details still need human review.

Keep progress claims in [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md).

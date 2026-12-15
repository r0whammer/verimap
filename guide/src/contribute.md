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

- `just docs` builds the guide and [code reference](reference.md). Open `target/guide/index.html`. Cache locked dependencies with `cargo fetch --locked` before working offline.
- `just docs-check` also checks local chapter links, headings, assets and links into rustdoc. It skips external sites.
- Rustdoc runs with warnings and missing documentation treated as errors for every workspace library. Document public items, including units and failure conditions. Private items appear in the reference even without comments, so explain their invariants during review.

Keep progress claims in [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md).

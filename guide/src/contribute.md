# Contribute

Work comes from [GitHub issues](https://github.com/r0whammer/verimap/issues). [CLAUDE.md](https://github.com/r0whammer/verimap/blob/main/CLAUDE.md) has the full rules for people and agents: how to pick work, check it and merge it.

## Labels

| Label | Meaning |
| --- | --- |
| `agent:auto` | An agent can finish this. It may also merge it, once [#146](https://github.com/r0whammer/verimap/issues/146) is done |
| `agent:review` | An agent does the work, and the owner approves before merge |
| `owner:session` | Needs the owner in person |
| `area:` … | The part of the project. Agents avoid working in the same area at the same time |
| `P0`, `P1`, `P2` | Urgency, highest first |

## Run the checks

Install the [requirements](https://github.com/r0whammer/verimap/blob/main/README.md#requirements) and enter the shell with `nix develop --accept-flake-config`. Run `just` for the recipe list.

```sh
just fmt-check
just lint
just rust-test
```

For the full checks, run `just proofs-cache` once to fetch the Lean cache, then `just verify`. See the [coverage policy](https://github.com/r0whammer/verimap/blob/main/docs/coverage.md) for the rules on new code.

## Update this guide

Edit chapters in `guide/src` and register new ones in `SUMMARY.md`. Use relative Markdown links between chapters. Screenshots must show generated or freely licensed data, never a real home. Store them in `guide/src/images` and explain the result in a caption. Check the narrow layout as well.

- `just docs` builds the guide and [code reference](reference.md). Open `target/guide/index.html`. Cache locked dependencies with `cargo fetch --locked` before working offline.
- `just docs-check` also checks local chapter links, headings, assets and links into rustdoc. It skips external sites.
- Rustdoc runs with warnings and missing documentation treated as errors for every workspace library. Document public items, including units and failure conditions. Private items appear in the reference even without comments, so explain their invariants during review.

Keep progress claims in [implementation status](https://github.com/r0whammer/verimap/blob/main/docs/status.md).

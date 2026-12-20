# Contributing to RunuX

Thanks for helping. RunuX is a small kernel, and the most useful contributions
are small, verifiable changes.

## Before you open a pull request

1. Run the library tests: `cargo test --workspace`. Kernel builds need
   `rustup target add x86_64-unknown-none` and `gcc`.
2. Run the BIOS boot test: `bash scripts/x86_64_boot_test.sh`.
3. If you touch the boot path or the serial code, also run the UEFI boot test
   (see the README).
4. Put the commands and their output in the PR description. Do not claim a
   result you did not run.

## Community challenge

Optimization and test PRs can enter the free challenge: see
[docs/BOUNTY.md](docs/BOUNTY.md) and [docs/REPRODUCE.md](docs/REPRODUCE.md).

## Rules

- `no_std` for all kernel crates.
- No `todo!()`, `unimplemented!()`, placeholder return values, or stub
  functions that return fixed error codes. If a feature is not written, leave
  it out and say so in the docs.
- Every `unsafe` block needs a `// SAFETY:` comment that explains why the
  operation is sound.
- Do not add `#[allow(...)]` for lints without a reason in a comment.

## Licensing

By contributing you agree that your contribution is licensed under the GNU
General Public License, version 2 only (`GPL-2.0-only`).
# Contributing to sage-docket

Before opening a pull request against `sage-docket`, review the repository expectations below.

## Local verification

GitHub Actions workflows are disabled to avoid cloud CI costs. Run the verification script on your workstation before opening a pull request:

```sh
./scripts/ci.sh
```

That script checks `rustfmt` formatting, runs `cargo clippy --all-targets -- -D warnings` with `CARGO_BUILD_JOBS=1`, and runs the single-threaded test suite (`CARGO_BUILD_JOBS=1 cargo test -- --test-threads=1`). Behavioral changes need real tests exercising actual code paths rather than mocks.

## Ownership and code rules

Changes require approval from `@nelsondsouza-dev`, as listed in [`CODEOWNERS`](.github/CODEOWNERS). Keep each pull request scoped to one logical slice. Never introduce `unsafe` code (`#![forbid(unsafe_code)]`), `.unwrap()` calls in non-test code (`#![deny(clippy::unwrap_used)]`), hardcoded local paths, hostnames, or secrets.

## License and attribution

By submitting a pull request or patch, you license your contribution under the [Apache License, Version 2.0](LICENSE) and preserve the attribution notices in [`NOTICE`](NOTICE) per Apache-2.0 Section 4(d) and Section 5.

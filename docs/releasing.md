# Releasing SQL-lang

Releases are built by [`.github/workflows/release.yaml`](../.github/workflows/release.yaml). A version tag builds the CLI on native GitHub-hosted runners and publishes one GitHub release with all platform archives and a checksum file.

## Artifacts

For a tag such as `v0.1.0`, the workflow produces:

```text
sqlang-v0.1.0-aarch64-apple-darwin.tar.gz
sqlang-v0.1.0-x86_64-apple-darwin.tar.gz
sqlang-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
sqlang-v0.1.0-aarch64-unknown-linux-gnu.tar.gz
sqlang-v0.1.0-x86_64-pc-windows-msvc.zip
SHA256SUMS
```

The tag name, including its leading `v`, is part of each archive name. All release binaries are built with `--locked --release --package sqlang-cli` and all default language backends. Unix binaries are stripped when the platform provides a compatible `strip` command.

## Before tagging

1. Choose the new version and update `version` under `[workspace.package]` in the root `Cargo.toml`.
2. Refresh `Cargo.lock` if the workspace package version changed:

   ```bash
   cargo check --workspace --locked
   ```

   If the lockfile must record the new version, run `cargo check --workspace`, review the lockfile change, and then repeat the locked check.

3. Move the relevant `CHANGELOG.md` section from `Unreleased` to the new version and date.
4. Update concrete version numbers in `README.md` and `docs/installation.md` if they name the previous release.
5. Run the full verification suite:

   ```bash
   cargo test --workspace --locked
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo fmt --all -- --check
   ```

6. Commit the source, lockfile, documentation, and workflow changes. Ensure the working tree is clean.
7. Push `main` and confirm that the GitHub repository contains the intended release commit.

## Publish a release

Create an annotated tag whose name matches the Cargo package version, prefixed by `v`:

```bash
git tag -a v0.1.0 -m "SQL-lang v0.1.0"
git push origin v0.1.0
```

Pushing the tag starts the workflow. The build matrix runs independently; the release job waits for every platform to succeed. It then creates the GitHub release, generates notes from the tagged commits and pull requests, uploads the archives, and adds `SHA256SUMS`.

The workflow uses the repository-scoped `GITHUB_TOKEN` with `contents: write`; no separate release token is required. The tag must already exist on GitHub because the publish step uses `gh release create --verify-tag`.

## Test the build matrix without publishing

Open **Actions → Release → Run workflow** and enter an artifact version such as `dev` or `v0.1.0-test`. Manual builds produce workflow artifacts but do not create a GitHub release.

This checks native compilation and packaging on all five targets. It does not publish binaries or alter existing releases.

## Verify a published release

Download the release assets into a temporary directory and check them on macOS:

```bash
shasum -a 256 -c SHA256SUMS
```

Or on Linux:

```bash
sha256sum -c SHA256SUMS
```

Extract each archive and smoke-test the binary on its native platform:

```bash
tar -xzf sqlang-v0.1.0-aarch64-apple-darwin.tar.gz
./sqlang help
./sqlang --compact "SELECT function AS f (path, line, text) FROM 'src/lib.rs' WHERE f.name = 'main' LIMIT 1"
```

For a release candidate, test both read and dry-run write statements in a disposable source checkout. Do not use `--write` as a smoke test in the release repository itself.

## Re-running or replacing a release

A tag identifies an immutable source revision. Do not move a public tag to another commit. If a release is broken, publish a new patch version with a new tag. Deleting releases, tags, or uploaded assets can break downstream checksums and installation instructions, so treat those operations as exceptional maintenance rather than part of the normal release process.

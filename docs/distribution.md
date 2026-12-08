# Distribution and updates

SQL-lang is distributed as prebuilt GitHub Release archives, a Homebrew formula, and Rust crates. Choose one installation method and update through the same method so the package manager can track the installed version.

## Homebrew

On macOS or Linux with [Homebrew](https://brew.sh):

```bash
brew trust vitalics/tap
brew install vitalics/tap/sqlang
sqlang help
```

The tap is hosted at [vitalics/homebrew-tap](https://github.com/vitalics/homebrew-tap). The formula selects the archive for the current CPU and operating system and verifies its SHA-256 digest during installation.

Update and uninstall:

```bash
brew update
brew upgrade sqlang
brew uninstall sqlang
```

Use Homebrew rather than `self-update` for this installation. Replacing a file inside Homebrew's versioned prefix would leave Homebrew's package metadata out of sync.

## Cargo

Install the CLI from [crates.io](https://crates.io/crates/sqlang-cli):

```bash
cargo install sqlang-cli --locked
sqlang help
```

Update or uninstall:

```bash
cargo install sqlang-cli --locked --force
cargo uninstall sqlang-cli
```

Cargo places the binary in `~/.cargo/bin` by default. Use Cargo rather than `self-update` so the installation remains consistent with Cargo's tracking files.

To compile only selected language backends:

```bash
cargo install sqlang-cli --locked --no-default-features \
  --features lang-js,lang-py
```

The library crates are also published separately as `sqlang-core`, `sqlang-scip`, and the `sqlang-lang-*` backend crates. Most users need only `sqlang-cli`.

## Standalone binaries

Download an archive and `SHA256SUMS` from [GitHub Releases](https://github.com/vitalics/sqlang/releases), verify it, and place the executable on `PATH`. Platform-specific commands are in [Installation](installation.md).

Standalone installations support the built-in updater:

```bash
# Query the latest release metadata; do not download or replace anything
sqlang self-update --check

# Download, verify, and install the latest release
sqlang self-update

# Install a particular release tag
sqlang self-update --version v0.2.0

# Show updater options
sqlang self-update --help
```

A successful update prints the old and new release tags. If the current version already matches the selected release, the command makes no changes.

### What self-update verifies

1. It selects the release target from the current operating system and CPU architecture.
2. It fetches release metadata from the GitHub API over HTTPS.
3. It downloads `SHA256SUMS` and the matching `.tar.gz` or `.zip` archive from the same GitHub release.
4. It requires the checksum file to contain that exact archive name and verifies the archive's SHA-256 digest.
5. It extracts only the expected root-level `sqlang` or `sqlang.exe` binary, with response and output size limits.
6. It writes a temporary executable beside the current one and atomically replaces the current executable using `self-replace`.

A network failure, malformed response, missing asset, invalid archive, checksum mismatch, or file-permission error aborts the update. The downloaded bytes are not executed before checksum verification. On Unix, the replacement is marked executable.

The command needs write permission in the directory containing the running `sqlang` binary. If the binary is owned by another user, update it with the same installation procedure and account originally used; do not run the updater with elevated privileges merely to bypass a permission error.

`self-update` is not intended for Homebrew- or Cargo-managed installations. It also cannot build from source on an unsupported platform; use `cargo install --path crates/sqlang-cli` from a source checkout there.

## Release artifacts

Each tagged release contains:

| Platform | Artifact suffix |
|---|---|
| macOS Apple Silicon | `aarch64-apple-darwin.tar.gz` |
| macOS Intel | `x86_64-apple-darwin.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 | `aarch64-unknown-linux-gnu.tar.gz` |
| Windows x86_64 | `x86_64-pc-windows-msvc.zip` |

Archive names include the release tag, for example `sqlang-v0.2.0-aarch64-apple-darwin.tar.gz`. See [Releasing](releasing.md) for the build workflow and publication procedure.

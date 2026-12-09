# Installation

SQL-lang is a single command-line binary with all supported language backends enabled by default. It does not require Node.js, Python, a database, or a language server at query time.

## Homebrew

```bash
brew trust vitalics/tap
brew install vitalics/tap/sqlang
sqlang help
```

Update with `brew update && brew upgrade sqlang`.

## Cargo

```bash
cargo install sqlang-cli --locked
sqlang help
```

Update with `cargo install sqlang-cli --locked --force`.

See [Distribution and updates](distribution.md) for package-manager behavior and the standalone `self-update` command.

## Prebuilt binaries

Download an archive from [GitHub Releases](https://github.com/vitalics/sqlang/releases):

| Platform | Target in the archive name |
|---|---|
| macOS on Apple Silicon | `aarch64-apple-darwin` |
| macOS on Intel | `x86_64-apple-darwin` |
| Linux x86_64 (glibc) | `x86_64-unknown-linux-gnu` |
| Linux ARM64 (glibc) | `aarch64-unknown-linux-gnu` |
| Windows x86_64 | `x86_64-pc-windows-msvc` |

The examples below use release `v0.2.1`. Replace it when installing a later release.

### macOS or Linux

For Apple Silicon macOS:

```bash
curl -LO https://github.com/vitalics/sqlang/releases/download/v0.2.1/sqlang-v0.2.1-aarch64-apple-darwin.tar.gz
tar -xzf sqlang-v0.2.1-aarch64-apple-darwin.tar.gz
install sqlang /usr/local/bin/sqlang
```

For x86_64 Linux:

```bash
curl -LO https://github.com/vitalics/sqlang/releases/download/v0.2.1/sqlang-v0.2.1-x86_64-unknown-linux-gnu.tar.gz
tar -xzf sqlang-v0.2.1-x86_64-unknown-linux-gnu.tar.gz
install sqlang ~/.local/bin/sqlang
```

If `/usr/local/bin` or `~/.local/bin` is not writable or not on `PATH`, choose another directory. A user-local installation needs no administrator privileges:

```bash
mkdir -p "$HOME/.local/bin"
install sqlang "$HOME/.local/bin/sqlang"
export PATH="$HOME/.local/bin:$PATH"
```

Add the `export` line to your shell startup file to make it persistent.

### Windows PowerShell

```powershell
$version = "v0.2.1"
$target = "x86_64-pc-windows-msvc"
$archive = "sqlang-$version-$target.zip"
Invoke-WebRequest `
  -Uri "https://github.com/vitalics/sqlang/releases/download/$version/$archive" `
  -OutFile $archive
Expand-Archive $archive -DestinationFolder "$env:LOCALAPPDATA\Programs\sqlang"
$env:Path = "$env:LOCALAPPDATA\Programs\sqlang;$env:Path"
sqlang help
```

To persist the user PATH, add `%LOCALAPPDATA%\Programs\sqlang` in Windows environment settings or use your preferred package-management tooling.

## Verify a download

Download `SHA256SUMS` from the same release, place it beside the archives, and verify the selected file.

macOS:

```bash
shasum -a 256 -c SHA256SUMS --ignore-missing
```

Linux:

```bash
sha256sum -c SHA256SUMS --ignore-missing
```

Windows PowerShell, replacing the archive name as needed:

```powershell
$expected = (Get-Content .\SHA256SUMS |
  Select-String 'sqlang-v0.2.1-x86_64-pc-windows-msvc.zip').ToString().Split()[0]
$actual = (Get-FileHash .\sqlang-v0.2.1-x86_64-pc-windows-msvc.zip -Algorithm SHA256).Hash.ToLower()
if ($actual -ne $expected) { throw "Checksum mismatch" }
```

A mismatch means the download is corrupt or does not match the release. Do not run that binary.

## Build and install from source

### Requirements

- A stable Rust toolchain installed through [rustup](https://rustup.rs/).
- A C/C++ compiler supported by the `cc` crate, required by tree-sitter grammars. On macOS, install Xcode Command Line Tools. On Linux, install your distribution's C/C++ build tools. On Windows, use MSVC Build Tools.

```bash
git clone https://github.com/vitalics/sqlang.git
cd sqlang
cargo install --locked --path crates/sqlang-cli
sqlang help
```

Cargo installs into `~/.cargo/bin` by default. Ensure that directory is on `PATH`.

To update a source installation:

```bash
cd sqlang
git pull --ff-only
cargo install --locked --path crates/sqlang-cli --force
```

### Minimal backend build

All language features are enabled by default. You can compile only selected backends by disabling defaults and listing features:

```bash
cargo install --locked --path crates/sqlang-cli \
  --no-default-features --features lang-js,lang-py
```

Available features are `lang-js`, `lang-py`, `lang-rust`, `lang-go`, `lang-csharp`, `lang-java`, `lang-kotlin`, `lang-c`, `lang-cpp`, and `lang-docker`. Prebuilt releases include all of them.

## First run

Change into any source repository and run:

```bash
sqlang help
sqlang --compact "SELECT function AS f (lang, name, path, line) LIMIT 10"
```

The second command lists up to ten function-like definitions across every enabled backend. It respects `.gitignore`, `.ignore`, and hidden-file exclusions.

Install the optional terminal manual from a source checkout:

```bash
man man/sqlang.1
```

## Troubleshooting

### `sqlang: command not found`

Confirm the installation directory is on `PATH`:

```bash
command -v sqlang
echo "$PATH"
```

Open a new shell after changing PATH settings.

### No rows are returned

- Run from the intended repository root; relative globs use the current working directory.
- Check that the extension is supported in [Categories and kinds](kinds.md).
- Remember that hidden and ignored files are skipped.
- Run `EXPLAIN ANALYZE SELECT ...` to see where files or rows were filtered out.
- Remove an overly narrow `FROM`, `WHERE`, or `LIMIT` while debugging.

```bash
sqlang "EXPLAIN ANALYZE SELECT function AS f (path, line) FROM 'src/**/*.ts' WHERE f.name = 'missing'"
```

A successful query with no matches still exits with status 0. Invalid syntax, unknown fields, and failed write plans exit with status 1.

### C or C++ declarations look incomplete

SQL-lang does not run the C/C++ preprocessor. Conditional compilation and macro-generated declarations can be absent, and heavily macro-wrapped C++ headers can lose their owning class or namespace. Query the expanded source if exact preprocessor-dependent results are required. See [C++ specifics](kinds.md#c-specifics-1).

# scip-erlang

[![CI](https://github.com/jafreck/scip-erlang/actions/workflows/ci.yml/badge.svg)](https://github.com/jafreck/scip-erlang/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Semantic [SCIP](https://scip-code.org/) code intelligence indexer for Erlang,
powered by the
[Erlang Language Platform](https://github.com/WhatsApp/erlang-language-platform)
(ELP).

`scip-erlang` translates ELP's resolved whole-project semantic graph into
standard SCIP protobuf (`index.scip`), ready for
[Sourcegraph](https://sourcegraph.com/),
[Lore](https://github.com/jafreck/Lore), and any other SCIP consumer. Because
it reuses ELP's compiler-grade analysis rather than heuristic parsing or
per-token LSP polling, cross-module calls, arity overloads, macros, records,
types, behaviours, and shadowed local bindings resolve accurately in a single
pass.

---

## Highlights

- **Full semantic resolution** — arity-qualified functions (including every
  clause head of multi-clause definitions), modules (including remote call/type
  qualifiers like `beta` in `beta:twice(X)`), types, opaque types, records
  (including macro-named `-record(?MODULE, ...)` and `-record(?STATE, ...)`),
  record fields (including synthesized definitions for `.hrl` headers), macros
  (with and without arity), headers (`-include` / `-include_lib`), `-import`
  aliases, and behaviour callbacks.
- **Automatic package versioning** — discovers literal versions automatically
  from `.app.src`, `.app`, and `rebar.lock` (Hex packages and Git tags/refs),
  supports `--otp-version` for OTP libraries, and lets `--application-version`
  override any package.
- **Behaviour relationships** — attaches `is_implementation` and `is_reference`
  SCIP relationships from implementing functions to both project-local and OTP
  behaviour callbacks (such as `gen_server`).
- **Scoped locals & eqWAlizer types** — tracks file-scoped variables including
  shadowed bindings in `fun`s, attaches eqWAlizer types to
  `signature_documentation`, and preserves flow-narrowed occurrence types in
  `override_documentation`.
- **Rich hover metadata** — preserves `-spec`, `-type`, `-opaque`, and
  `-record` signatures without duplicating code blocks in prose documentation,
  renders OTP 27 `-doc` and `-moduledoc` attributes into clean markdown prose,
  and retains deprecation reasons and macro expansions.
- **Production resilience & scale** — streams ELP's Glean JSON directly into
  typed structs without intermediate DOM trees, tolerates unknown future ELP
  predicates with a warning (`--strict-schema` to reject), supports legacy
  Latin-1 (`%% coding: latin-1`) files and OTP 27 sigils/triple-quoted strings,
  supports `--timeout`, `--allow-partial`, `--exclude`, and safe raw-span
  fallback (`--strict-spans` to fail hard).
- **Deterministic & safe** — byte-for-byte reproducible output (verified across
  repeated live runs and real-world Erlang repositories up to 96k+ occurrences),
  atomic file replacement, and protection against overwriting inputs or sources.
- **Drop-in Docker & offline conversion** — includes a multi-arch `Dockerfile`
  bundling `scip-erlang` + ELP + OTP 27.3 + Rebar3, plus `--from-glean` offline
  conversion without an Erlang installation.

---

## Requirements

- **To build `scip-erlang`:** Rust **1.85** or newer (no Erlang, ELP, or
  `protoc` required).
- **To index a project live:**
  1. **ELP**, tested with release
     [`2026-11-30`](https://github.com/WhatsApp/erlang-language-platform/releases/tag/2026-11-30).
  2. **Erlang/OTP** matching your ELP binary's OTP version (CI tests OTP
     **27.3**; macOS local testing uses OTP **27.3.4.20**).
  3. **Rebar3 3.24.0+** for Rebar3 projects. Projects configured via an explicit
     ELP `build_info.json` manifest do not require Rebar3.

> **Security note:** ELP may execute project build tools (such as Rebar3) and
> `rebar.config.script`. Only index projects whose build configuration you
> trust.

### Installing ELP and Erlang/OTP

Download the ELP archive matching your OS, CPU architecture, and OTP version
from the
[ELP `2026-11-30` release](https://github.com/WhatsApp/erlang-language-platform/releases/tag/2026-11-30),
extract `elp`, and place it on `PATH` (or pass `--elp /path/to/elp`).

On macOS with Homebrew's keg-only `erlang@27`, you can either prepend it to
`PATH` or pass `--erl` and `--escript` directly:

```sh
brew install erlang@27

# Option A: add to PATH
export PATH="$(brew --prefix erlang@27)/bin:$PATH"

# Option B: pass explicitly to scip-erlang
scip-erlang index \
  --project /path/to/project \
  --erl "$(brew --prefix erlang@27)/bin/erl" \
  --escript "$(brew --prefix erlang@27)/bin/escript"
```

---

## Installation

### Docker (zero toolchain setup — recommended for CI)

The included [Dockerfile](Dockerfile) bundles `scip-erlang`, ELP `2026-11-30`,
Erlang/OTP `27.3`, and Rebar3 `3.24.0` (all cryptographically verified via
SHA-256) for `linux/amd64` and `linux/arm64`:

```sh
docker build -t scip-erlang .
docker run --rm -v /path/to/project:/workspace scip-erlang \
  index --project /workspace --otp-version 27.3
```

### Prebuilt binaries

Tagged releases (`v*`) publish checksummed archives (`SHA256SUMS.txt`) for
Linux (`x86_64`, `aarch64`), macOS (`arm64`, `x86_64`), and Windows (`x86_64`)
on the [GitHub Releases](https://github.com/jafreck/scip-erlang/releases) page.

### From source

```sh
gh repo clone jafreck/scip-erlang
cd scip-erlang
cargo install --path . --locked
```

---

## Quick Start

### 1. Rebar3 project or umbrella

```sh
scip-erlang index --project /path/to/project
```

By default, this writes `/path/to/project/index.scip`. Pass `-o` / `--output`
to write elsewhere (relative `--output` paths resolve against your current
working directory):

```sh
scip-erlang index \
  --project /path/to/project \
  --output ./my-project.scip \
  --application-version my_app=1.2.3 \
  --application-version some_dep=4.5.6
```

Point `--project` at the actual repository/project root (where `rebar.config`
lives), not a nested source subdirectory. Resolve private dependencies in your
normal build environment before indexing.

### 2. Custom projects without Rebar3 (`build_info.json`)

Create an ELP
[`build_info.json`](https://whatsapp.github.io/erlang-language-platform/docs/get-started/configure-project/custom-project/):

```json
{
  "apps": [
    {
      "name": "my_app",
      "dir": ".",
      "src_dirs": ["src"],
      "include_dirs": ["include"]
    }
  ],
  "deps": []
}
```

Application `dir` paths are relative to the manifest's directory; `src_dirs`
and `include_dirs` are relative to each application directory:

```sh
scip-erlang index --project /path/to/project/build_info.json
```

### 3. Converting a saved ELP export (`--from-glean`)

```sh
elp glean --project /path/to/project --to /tmp/facts.json --print-metrics
scip-erlang index \
  --project /path/to/project \
  --from-glean /tmp/facts.json \
  --output ./index.scip
```

The source checkout must match the revision that produced `facts.json`.
`scip-erlang` validates line byte-lengths, UTF-8 boundaries, and expected
identifier tokens against the files on disk, but Glean exports do not embed
file checksums, so same-length edits cannot be guaranteed to be caught.

---

## CLI Reference

```text
scip-erlang index [OPTIONS]
```

| Option | Default | Description |
|---|---|---|
| `--project <PATH>` | `.` | Project directory (Rebar3/Buck2) or explicit ELP `build_info.json`. |
| `-o, --output <PATH>` | `<project-root>/index.scip` | Destination `.scip` file. Explicit relative paths resolve against the current working directory. |
| `--elp <PATH>` | `elp` | Path or executable name for ELP (conflicts with `--from-glean`). |
| `--erl <PATH>` | *(from `PATH`)* | Path to `erl` forwarded to ELP (conflicts with `--from-glean`). |
| `--escript <PATH>` | *(from `PATH`)* | Path to `escript` forwarded to ELP (conflicts with `--from-glean`). |
| `--timeout <SECONDS>` | *(none)* | Maximum time to wait for ELP before terminating the subprocess (conflicts with `--from-glean`). |
| `--allow-partial` | `false` | Proceed with a warning when ELP reports per-file indexing errors instead of aborting (conflicts with `--from-glean`). |
| `--from-glean <PATH>` | *(none)* | Convert a saved ELP `erlang.2` JSON export instead of invoking ELP. |
| `--exclude <PATTERN>` | *(none)* | Exclude relative paths or glob patterns (e.g. `test/`, `**/*_SUITE.erl`); repeatable. |
| `--strict-schema` | `false` | Fail on unrecognized ELP Glean predicates instead of warning and skipping them. |
| `--strict-spans` | `false` | Fail instead of falling back to raw ELP spans when identifier narrowing cannot locate a token. |
| `--application-version <APP=VERSION>` | *(auto-discovered)* | Package version override for an OTP application; repeatable. Takes precedence over auto-discovered versions. |
| `--otp-version <VERSION>` | *(none)* | Default package version for Erlang/OTP standard applications (e.g. `27.3`). |
| `--no-auto-versions` | `false` | Disable automatic version discovery from `.app.src`, `.app`, and `rebar.lock`. |
| `--application-name <NAME>` | *(none)* | Explicit package name if ELP reports an owning application as `unknown`. |

---

## Supported Erlang Constructs & SCIP Mapping

| Erlang Construct | Example SCIP Symbol | SCIP `Kind` | Notes |
|---|---|---|---|
| Module | `scip-erlang hex alpha 0.1.0 alpha/` | `Module` | Includes `-moduledoc`, behaviours list, ExDoc links, and remote call/type qualifier references (`beta` in `beta:twice(X)`). |
| Function | `scip-erlang hex alpha 0.1.0 alpha/run(1).` | `Function` | Arity-disambiguated; marks every head of multi-clause functions; carries `-spec`, cleaned `-doc`/EDoc prose, export/NIF/on_load/deprecation metadata, and function `enclosing_range`. |
| Behaviour callback | `scip-erlang otp stdlib 27.3 gen_server/callbacks/init(1).` | `AbstractMethod` | Implementing functions link via `Relationship` (`is_implementation` + `is_reference`) without duplicate overlapping occurrences. |
| Macro (constant) | `scip-erlang hex alpha 0.1.0 ` `` `shared.hrl` `` `/VALUE!` | `Macro` | Usage occurrences carry expanded code in `override_documentation`. |
| Macro (with arity) | `scip-erlang hex alpha 0.1.0 ` `` `shared.hrl` `` `/` `` `ADD/1` `` `!` | `Macro` | Distinguishes `VALUE` from `VALUE/0` and `ADD/1`. |
| Type / `-opaque` | `scip-erlang hex beta 0.2.0 beta/types/` `` `tagged/1` `` `#` | `TypeAlias` | Arity-disambiguated; carries full `-type` / `-opaque` signature. |
| Record | `scip-erlang hex alpha 0.1.0 alpha/records/local#` | `Struct` | Carries full `-record(...)` signature, including macro-named records (`-record(?MODULE, ...)`). |
| Record field | `scip-erlang hex alpha 0.1.0 alpha/records/local#value.` | `Field` | Resolved in definitions (including synthesized definitions inside `.hrl` headers), patterns, constructions, updates, accesses, and `#rec.field` indexes. |
| Header | `scip-erlang hex alpha 0.1.0 headers/` `` `shared.hrl` `` `:` | `File` | `-include` / `-include_lib` occurrences carry `SymbolRole::Import` on the quoted path literal. |
| Local variable | `local 639` | `Variable` | File-scoped with binding byte offset ID, `enclosing_symbol`, `Definition \| WriteAccess` vs `ReadAccess`, and eqWAlizer types. |

### Package managers and versions

- OTP applications (`AppType::Otp`) use the `otp` package manager; project and
  third-party applications use `hex` as the Erlang ecosystem namespace.
- By default, `scip-erlang` automatically discovers versions after ELP finishes
  (so Rebar3-fetched dependencies are included on the first run) in ascending
  precedence:
  1. `rebar.lock` (Hex package versions and Git tags/refs)
  2. Dependency `.app` / `.app.src` files (`deps/`, `_build/`)
  3. First-party `.app.src` / `.app` files (literal `{vsn, "..."}` strings)
  4. Explicit CLI `--application-version APP=VERSION` overrides
- Pass `--otp-version 27.3` to version Erlang/OTP standard applications, or
  `--no-auto-versions` to disable automatic discovery. Unspecified versions emit
  SCIP's `.` placeholder.
- Quoted Erlang atoms (such as `'strange-module':'with space'/1`) are unquoted
  and canonically escaped using SCIP backtick syntax.

---

## Inspecting an Index

With the official [SCIP CLI](https://github.com/scip-code/scip) (`v0.10.0`):

```sh
scip stats --from index.scip
scip print --json index.scip
scip snapshot --from index.scip --to /tmp/scip-snapshot --comment-syntax "%%" --strict=false
```

> **Note on SCIP CLI `v0.10.0` quirks:**
> - `scip lint` in `v0.10.0` validates `SymbolInformation.relationships` in the
>   same randomized Go map loop that populates document symbols, which causes
>   intermittent false-positive `"couldn't find"` errors for valid cross-file
>   behaviour callback relationships. Single-document indexes with external OTP
>   behaviour relationships pass `scip lint` cleanly (verified in CI), and the
>   test suite independently validates every symbol, occurrence, and
>   relationship target across all documents.
> - `scip snapshot` in `v0.10.0` requires `--strict=false` due to an upstream
>   formatter error-wrapping bug (`use --strict=false to ignore this error: %!w(<nil>)`).

---

## Determinism & Reproducibility

`scip-erlang` is designed to produce **byte-for-byte identical** `.scip` files
for the same project checkout:

- All documents, symbols, occurrences, relationships, documentation entries,
  and warnings are accumulated in ordered collections (`BTreeMap` / `BTreeSet`)
  and canonically sorted before protobuf serialization.
- Local variable symbols use deterministic binding byte offsets (`local <byte>`)
  rather than insertion counters.
- `ToolInfo` omits volatile command-line paths/arguments.
- Tests explicitly verify:
  1. Reversing all Glean predicate groups and fact arrays yields identical
     protobuf bytes.
  2. Repeated live ELP runs (both `build_info.json` and hermetic Rebar3 copies)
     yield byte-for-byte identical `.scip` files.
  3. Live ELP indexing in CI (Ubuntu Linux, OTP 27.3) matches the checked-in
     `tests/fixtures/workspace/glean.json` export byte-for-byte.

---

## Architecture

```text
Rebar3 / Buck2 / build_info.json
               │
               ▼
   elp --color never glean --print-metrics
               │  (validated metrics + streaming erlang.2 JSON)
               ▼
  ┌─────────────────────────────────────────────────────────┐
  │  scip-erlang                                            │
  │  src/elp.rs      — Subprocess execution, timeout, checks│
  │  src/glean.rs    — Streaming erlang.2 serde visitor     │
  │  src/versions.rs — .app.src / .app / rebar.lock parser  │
  │  src/source.rs   — Path confinement, Latin-1/UTF-8,     │
  │                    OTP 27 sigils & token narrowing      │
  │  src/symbols.rs  — Canonical SCIP symbol formatting     │
  │  src/index.rs    — Semantic graph → SCIP protobuf +     │
  │                    atomic temp-file persistence         │
  └─────────────────────────────────────────────────────────┘
               │
               ▼
          index.scip
```

ELP is invoked as an external binary rather than vendoring its internal Rust
workspace, keeping `scip-erlang` lightweight to compile and easy to upgrade as
new ELP/OTP releases ship.

---

## Real-World Corpus Validation

Tested end-to-end with `--strict-spans`, zero duplicate occurrence ranges, and
byte-for-byte determinism across repeated runs on production open-source Erlang
codebases:

| Repository | Build System | Documents | Symbols | Occurrences |
|---|---|---:|---:|---:|
| `eproxus/meck` *(CI)* | Rebar3 | 22 | 2,218 | 8,629 |
| `talentdeficit/jsx` | Rebar3 | 10 | 3,377 | 10,706 |
| `ninenines/ranch` | `build_info.json` | 17 | 2,451 | 7,822 |
| `ninenines/cowlib` *(CI)* | `build_info.json` | 29 | 12,874 | 37,089 |
| `ninenines/gun` | Rebar3 | 89 | 27,039 | 90,212 |
| `rabbitmq/ra` | Rebar3 | 99 | 28,193 | 96,610 |

CI continuously validates pinned commits of `eproxus/meck` and
`ninenines/cowlib` alongside the Docker image smoke test.

---

## Development & Testing

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
```

### Offline tests (no Erlang required)

`cargo test --all-targets` runs 29 offline tests across `tests/semantic.rs` and
`tests/cli.rs` using a real checked-in ELP export (`tests/fixtures/workspace/glean.json`).

### Live integration tests (ELP + OTP + Rebar3)

With ELP, matching Erlang/OTP, Rebar3 (`3.24.0+`), and optionally `scip`
available:

```sh
ELP=/path/to/elp SCIP=/path/to/scip cargo test --locked --test live -- --ignored
```

`tests/live.rs` verifies:

1. Repeated live `build_info.json` runs are byte-for-byte identical and match
   `--from-glean tests/fixtures/workspace/glean.json`.
2. Repeated live Rebar3 runs on a hermetic temporary copy are byte-for-byte
   identical without mutating the repository.
3. A standalone `gen_server` project passes default `--output`, determinism,
   and `scip lint` checks.
4. Legacy Latin-1 (`%% coding: latin-1`) and OTP 27 sigils index cleanly,
   deterministically, and pass `scip lint`.

After modifying any fixture under `tests/fixtures/workspace/`, regenerate the
checked-in export:

```sh
elp --color never glean \
  --project tests/fixtures/workspace/build_info.json \
  --to tests/fixtures/workspace/glean.json \
  --print-metrics
```

Fixture line endings are pinned to LF via `.gitattributes` so checked-in byte
offsets remain valid on Windows.

---

## Known Limitations

- **Dynamic dispatch & metaprogramming:** Dynamic calls (`apply/3`, variable
  module/function calls), parse transforms, and conditionally excluded
  preprocessor branches have the same coverage as ELP.
- **Duplicate header basenames within one app:** Upstream ELP's `HeaderDecl`
  identifies headers by `(app, basename)` rather than relative path, so two
  `.hrl` files with the same filename in one application share a header symbol.
- **Dynamic `{vsn, git}` / `{vsn, {cmd, ...}}` versions:** Auto-discovery only
  reads literal string versions from `.app.src`/`.app` and `rebar.lock`; pass
  `--application-version APP=VERSION` for dynamically computed versions.
- **Erlang-to-Thrift bridge:** ELP's `erlang.ErlangToThrift.2` facts are not
  translated into cross-language SCIP relationships (an explicit warning is
  emitted when present).
- **Whole-project batch indexing:** Indexing runs per project snapshot rather
  than incrementally. While JSON ingestion streams directly into typed structs,
  the resulting SCIP `Index` is assembled in memory before atomic write.

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

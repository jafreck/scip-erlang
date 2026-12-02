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

- **Full semantic resolution** — arity-qualified functions, modules, types,
  opaque types, records, record fields, macros (with and without arity),
  headers (`-include` / `-include_lib`), `-import` aliases, and behaviour
  callbacks.
- **Cross-application & OTP navigation** — distinguishes first-party/dependency
  applications (`hex`) from Erlang/OTP libraries (`otp`), emitting external
  symbols for dependencies and stdlib/ERTS references.
- **Behaviour relationships** — attaches `is_implementation` and `is_reference`
  SCIP relationships from implementing functions to both project-local and OTP
  behaviour callbacks (such as `gen_server`).
- **Scoped locals & eqWAlizer types** — tracks file-scoped variables including
  shadowed bindings in `fun`s, attaches eqWAlizer types to
  `signature_documentation`, and preserves flow-narrowed occurrence types in
  `override_documentation`.
- **Rich hover metadata** — preserves `-spec`, `-type`, `-opaque`, and
  `-record` signatures without duplicating code blocks in prose documentation,
  alongside `-moduledoc`, `-doc`, EDoc, deprecation reasons, and macro
  expansions.
- **Deterministic & safe** — byte-for-byte reproducible output independent of
  ELP fact order, strict schema/metrics validation, atomic file replacement,
  and protection against overwriting project inputs or source files.
- **Offline conversion** — converts saved ELP `erlang.2` Glean exports
  (`--from-glean`) without requiring Erlang or ELP on the conversion machine.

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
| `--from-glean <PATH>` | *(none)* | Convert a saved ELP `erlang.2` JSON export instead of invoking ELP. |
| `--application-version <APP=VERSION>` | *(none)* | Package version for an OTP application; repeatable. Omitted applications use SCIP's `.` placeholder. |
| `--application-name <NAME>` | *(none)* | Explicit package name if ELP reports an owning application as `unknown`. |

---

## Supported Erlang Constructs & SCIP Mapping

| Erlang Construct | Example SCIP Symbol | SCIP `Kind` | Notes |
|---|---|---|---|
| Module | `scip-erlang hex alpha 0.1.0 alpha/` | `Module` | Includes `-moduledoc`, behaviours list, and ExDoc links. |
| Function | `scip-erlang hex alpha 0.1.0 alpha/run(1).` | `Function` | Arity-disambiguated; carries `-spec`, `-doc`/EDoc, export/NIF/on_load/deprecation metadata, and function `enclosing_range`. |
| Behaviour callback | `scip-erlang otp stdlib . gen_server/callbacks/init(1).` | `AbstractMethod` | Implementing functions link via `Relationship` (`is_implementation` + `is_reference`) without duplicate overlapping occurrences. |
| Macro (constant) | `scip-erlang hex alpha 0.1.0 ` `` `shared.hrl` `` `/VALUE!` | `Macro` | Usage occurrences carry expanded code in `override_documentation`. |
| Macro (with arity) | `scip-erlang hex alpha 0.1.0 ` `` `shared.hrl` `` `/` `` `ADD/1` `` `!` | `Macro` | Distinguishes `VALUE` from `VALUE/0` and `ADD/1`. |
| Type / `-opaque` | `scip-erlang hex beta 0.2.0 beta/types/` `` `tagged/1` `` `#` | `TypeAlias` | Arity-disambiguated; carries full `-type` / `-opaque` signature. |
| Record | `scip-erlang hex alpha 0.1.0 alpha/records/local#` | `Struct` | Carries full `-record(...)` signature. |
| Record field | `scip-erlang hex alpha 0.1.0 alpha/records/local#value.` | `Field` | Resolved in definitions, patterns, constructions, updates, accesses, and `#rec.field` indexes. |
| Header | `scip-erlang hex alpha 0.1.0 headers/` `` `shared.hrl` `` `:` | `File` | `-include` / `-include_lib` occurrences carry `SymbolRole::Import` on the quoted path literal. |
| Local variable | `local 639` | `Variable` | File-scoped with binding byte offset ID, `enclosing_symbol`, `Definition \| WriteAccess` vs `ReadAccess`, and eqWAlizer types. |

### Package managers and versions

- OTP applications (`AppType::Otp`) use the `otp` package manager; project and
  third-party applications use `hex` as the Erlang ecosystem namespace.
- ELP's `erlang.2` export does not include application version numbers.
  Unspecified versions emit SCIP's `.` placeholder; pass
  `--application-version APP=VERSION` when cross-repository navigation or
  version disambiguation is required.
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
               │  (validated metrics + erlang.2 JSON)
               ▼
  ┌────────────────────────────────────────────────────────┐
  │  scip-erlang                                           │
  │  src/elp.rs     — Subprocess execution & metric checks │
  │  src/glean.rs   — Strict erlang.2 schema decoding      │
  │  src/source.rs  — Path confinement, UTF-8 ranges,      │
  │                   Erlang/OTP 27 token narrowing        │
  │  src/symbols.rs — Canonical SCIP symbol formatting     │
  │  src/index.rs   — Semantic graph → SCIP protobuf +     │
  │                   atomic temp-file persistence         │
  └────────────────────────────────────────────────────────┘
               │
               ▼
          index.scip
```

ELP is invoked as an external binary rather than vendoring its internal Rust
workspace, keeping `scip-erlang` lightweight to compile and easy to upgrade as
new ELP/OTP releases ship.

---

## Development & Testing

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
```

### Offline tests (no Erlang required)

`cargo test --all-targets` runs 21 offline tests across `tests/semantic.rs` and
`tests/cli.rs` using a real checked-in ELP export (`tests/fixtures/workspace/glean.json`):

- Cross-application, dependency, OTP, and `-import` resolution
- Behaviour callback `is_implementation` / `is_reference` relationships (local and OTP `gen_server`)
- Zero overlapping occurrences, definition-only `enclosing_range`, and non-duplicated signatures
- Shadowed locals, eqWAlizer types, and narrowed occurrence `override_documentation`
- OTP 27 triple-quoted strings, base-N literals (`16#ff`), character escapes, quoted atoms, CRLF, and UTF-8 columns
- Fact-order independence, schema/offset/conflict rejection, path confinement, symlinked roots, CLI flags, and atomic write protection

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

## Known Limitations & Remaining Gaps

### Upstream ELP / `erlang.2` limitations

- **Header record-field definitions:** ELP's Glean exporter currently emits
  record-field definition locations only for modules, not `.hrl` headers.
  References to fields of records defined in `.hrl` files keep accurate SCIP
  identities, but remain in `external_symbols` until ELP exports `.hrl` field
  definitions.
- **Duplicate header basenames within one app:** ELP's `HeaderDecl` identifies
  headers by `(app, basename)` rather than relative path, so two `.hrl` files
  with the same filename in one application share a header symbol.
- **Dynamic dispatch & metaprogramming:** Dynamic calls (`apply/3`, variable
  module/function calls), parse transforms, and conditionally excluded
  preprocessor branches have the same coverage as ELP.
- **No automatic application versions in Glean:** ELP does not emit `.app.src`
  or `rebar.lock` versions into `erlang.2`; callers must pass
  `--application-version APP=VERSION` for versioned cross-repo identities.
- **Raw `-doc` attribute text:** ELP exports OTP 27 `-doc` attributes as raw
  source syntax (e.g., `-doc "Doubles an integer.".`) rather than stripped
  markdown prose, unlike `-moduledoc`.
- **Erlang-to-Thrift bridge:** ELP's `erlang.ErlangToThrift.2` facts are not
  translated into cross-language SCIP relationships (an explicit warning is
  emitted when present).

### `scip-erlang` indexer gaps

- **Whole-project batch indexing only:** There is no incremental indexing mode,
  and saved JSON exports are loaded into memory rather than streamed.
- **No automatic `.app.src` / `rebar.lock` version discovery:** Automatically
  inferring static `{vsn, "..."}` and locked Hex versions (while keeping CLI
  overrides) is not yet implemented.
- **Multi-clause function heads:** ELP emits a single `DeclarationLocation` for
  a function spanning all clauses, so SCIP records the `Definition` occurrence
  on the first clause head rather than every clause head.
- **Module-name references in remote calls:** For `beta:twice(X)`, ELP emits a
  reference to `beta/twice(1).` on `twice` and does not emit a separate module
  occurrence on the `beta` qualifier token.
- **UTF-8 sources only:** Latin-1 (`%% coding: latin-1`) Erlang source files
  are rejected rather than transcoded.
- **No prebuilt release binaries yet:** Users currently build from source via
  `cargo install`; a tagged GitHub Release workflow publishing cross-platform
  binaries is a natural next step.

---

## License

Licensed under the [Apache License, Version 2.0](LICENSE).

# scip-erlang

Semantic [SCIP](https://scip-code.org/) indexes for Erlang, powered by the
[Erlang Language Platform](https://github.com/WhatsApp/erlang-language-platform)
(ELP).

`scip-erlang` reuses ELP's resolved semantic facts rather than guessing references
from names or issuing one LSP request per identifier. It emits standard SCIP
protobuf, usable by Sourcegraph, Lore, and other SCIP consumers.

## Features

- Functions with arity-qualified identities, modules, types, records, record
  fields, macros, headers, and behaviour callbacks.
- Cross-module and cross-application references, including dependency and OTP
  symbols resolved by ELP.
- File-scoped local variables, including shadowed bindings.
- Behaviour callback implementation relationships.
- Documentation, signatures, deprecation information, and occurrence-specific
  macro expansions when supplied by ELP.
- UTF-8 byte positions, quoted Erlang atoms, precise identifier ranges, and
  enclosing function ranges.
- Deterministic output, explicit partial-export failures, and atomic replacement
  of existing indexes.
- Conversion of saved ELP exports without an installed Erlang toolchain.

## Requirements

To build: **Rust 1.85 or newer**.

To index a project:

1. **ELP**, tested with release **2026-11-30**.
2. The **Erlang/OTP version matching your ELP binary**. OTP 27.3 builds are used
   in CI; OTP 27.3.4.20 is also tested locally.
3. **Rebar3 3.24.0 or newer** for Rebar3 projects. An explicit ELP JSON project
   manifest does not require Rebar3.

Download ELP from its
[releases](https://github.com/WhatsApp/erlang-language-platform/releases/tag/2026-11-30).
Choose the asset for your OS, architecture, and OTP version; extract `elp` and
put it on `PATH`. `erl` and `escript` must also be on `PATH`.

On macOS, a versioned Homebrew OTP installation can be selected without
overwriting other installed commands:

```sh
brew install erlang@27
export PATH="$(brew --prefix erlang@27)/bin:$PATH"
```

ELP can invoke build tools and project configuration scripts. Only index
projects whose build configuration you trust.

## Install

```sh
gh repo clone jafreck/scip-erlang
cd scip-erlang
cargo install --path . --locked
```

The binary is named `scip-erlang`. Building the binary does not require ELP,
Erlang, or protoc.

## Usage

Index a Rebar3 project or umbrella:

```sh
scip-erlang index --project /path/to/project
```

This writes `index.scip` in the project directory. Output paths are relative to
that directory, not the shell's working directory:

```sh
scip-erlang index \
  --project /path/to/project \
  --elp /path/to/elp \
  --output index.scip \
  --application-version my_app=1.2.3 \
  --application-version some_dependency=4.5.6
```

Use the actual project root, not an arbitrary source subdirectory. ELP performs
project discovery and build-system integration. Resolve private dependencies
using your normal build environment first.

### Projects without Rebar3

Provide an ELP `build_info.json`:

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

Application directories are relative to the manifest's directory; source and
include directories are relative to each application:

```sh
scip-erlang index --project /path/to/project/build_info.json
```

See ELP's
[custom project documentation](https://whatsapp.github.io/erlang-language-platform/docs/get-started/configure-project/custom-project/)
for additional configuration.

### Saved semantic exports

```sh
elp glean --project /path/to/project --to /tmp/facts.json --print-metrics
scip-erlang index \
  --project /path/to/project \
  --from-glean /tmp/facts.json
```

The source checkout must match the export exactly. File paths in the export must
be relative to the project root, or absolute paths inside it. Line metadata,
UTF-8 boundaries, and identifier text are checked, but Glean does not include
source hashes: same-length edits are not guaranteed to be detected. Do not edit
sources while indexing or reuse exports against another revision.

### Symbol identities and dependency versions

Symbols encode the owning OTP application, module, kind, and function/type/macro
arity. For example:

```text
scip-erlang hex my_app 1.2.3 example/run(1).
```

OTP libraries use the `otp` package manager; other applications use `hex` as the
Erlang ecosystem namespace, including applications fetched from Git or paths.
ELP's export does not contain application versions. Unspecified versions use
SCIP's `.` placeholder. Set `--application-version APP=VERSION` consistently when
cross-repository navigation or dependency-version disambiguation matters.

If ELP reports an owning application as `unknown`, indexing fails instead of
giving unrelated projects the same package identity. Prefer fixing the ELP
configuration; `--application-name NAME` explicitly names otherwise unknown
applications in a single-application project.

### Inspect an index

With the [SCIP CLI](https://github.com/scip-code/scip):

```sh
scip print --json /path/to/project/index.scip
scip snapshot --from /path/to/project/index.scip --to /tmp/scip-snapshot
```

SCIP CLI v0.10.0's `lint` has an upstream ordering defect: it checks relationships
before all other documents' symbols have been registered, and iterates documents
in randomized map order. Consequently, valid cross-file callback relationships
can produce intermittent "couldn't find" errors. The test suite checks all
relationship targets independently; the relationships are not removed to
accommodate this validator bug.

## Supported scope and limitations

- Semantic coverage follows ELP's `erlang.2` export. Unsupported schema versions,
  unrecognized predicates, malformed facts, invalid ranges, or reported
  per-file indexing failures cause a nonzero exit without replacing the index.
- Dynamic calls that ELP cannot resolve are not fabricated. Macro-generated and
  conditionally compiled code has the same coverage as ELP.
- ELP currently omits some header record-field definition locations. Those
  references retain their semantic identities but can remain external symbols.
- Variable type annotations require ELP/eqWAlizer to supply them. Annotations
  without corresponding scope facts are explicitly warned about and omitted.
- Generated Erlang-to-Thrift bridge facts are not translated into cross-language
  SCIP relationships; their presence produces a warning.
- Headers have file symbols anchored at their first character. Empty headers
  retain symbol information without inventing a source occurrence.
- Sources must be UTF-8. Symlinks resolving outside the project root are not
  read or included as documents.
- Indexing is whole-project, not incremental. Saved JSON exports are loaded into
  memory; this adapter does not stream individual Glean facts.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release --locked
```

The default tests use a checked-in real ELP export and do not require Erlang.
They cover symbol/relationship integrity, cross-application navigation, local
scopes, macro arities, UTF-8 ranges, deterministic output, malformed exports,
path confinement, and subprocess/atomic-write failures.

Run live integration tests with ELP, Rebar3, and a matching OTP on `PATH`:

```sh
ELP=/path/to/elp SCIP=/path/to/scip cargo test --test live -- --ignored
```

`SCIP` is optional and enables decoding the result using the official SCIP CLI.
CI runs the live tests as well as offline tests on Linux, macOS, and Windows.
Fixture line endings are pinned to LF because saved semantic offsets must match
the source bytes.

Regenerate the checked-in export after changing Erlang fixtures:

```sh
elp glean \
  --project tests/fixtures/workspace/build_info.json \
  --to tests/fixtures/workspace/glean.json \
  --print-metrics
```

## Architecture

```text
Project / ELP build_info.json
          |
          v
ELP glean --print-metrics
          |
          v
Typed erlang.2 facts -> validated source spans -> stable SCIP symbols
          |
          v
SCIP protobuf -> atomic index.scip replacement
```

ELP is an external executable, not an embedded copy of its internal Rust
workspace. The adapter uses the official SCIP Rust bindings and does not
maintain its own protobuf schema.

## License

[Apache-2.0](LICENSE).

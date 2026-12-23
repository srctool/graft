# Test fixtures

Imported unchanged from the Kotlin app: `srctool/graft-kotlin` (private mirror), directory `fixtures/`, at commit
`374c842` ("Merge pull request #188 from srctool/fix/graph-lanes"). 36 files, 119,027 bytes.
Nothing was edited; `.gitattributes` here turns line-ending conversion off, because the `.bin` files are
raw git output and the goldens are compared byte for byte.

| Directory | What it is | Role |
|---|---|---|
| `git/<command>/<case>.bin` | Raw stdout of one git command, recorded from a generated repository (`-z`, `--porcelain=v2`, `%x00` formats; includes non-UTF-8 paths and messages, renames, binary files, submodules, conflicts, detached/unborn/gone-upstream status) | **Input** of the parsers (S1). Kotlin tests read them with `Fixtures.read(command, case)` |
| `layout/<case>.txt` | Lane-layout output for the generated commit graphs (`linear`, `branch-and-merge`, `octopus`, `criss-cross`, `lane-reuse`, `several-roots`, ...) | **Golden files**: the Kotlin expected outputs of the graph layout, byte for byte. The Rust layout (S0-6, S1) must reproduce them, or a difference must be explained |
| `app/state-v1-before-adr27.json` | A per-repository UI state file as written before ADR-27 | Input of a migration test |

Notes for the Rust side:

- The expected outputs of the *parsers* are not files. They were assertions inside the Kotlin tests
  (`module/data/git/src/test/.../*ParserTest.kt`), so the Rust parsers need their own expectations
  written from the Kotlin tests at the same commit. The `.bin` files stay the shared input.
- The `layout/*.txt` text format is the Kotlin one (glyph row, then `lane N cN | segments`). The commit graphs
  that produced each golden are built in the Kotlin layout tests, not stored here.
- `git/remote/credentials.bin` contains fake userinfo (`ann:s3cret@example.invalid`) on purpose: it checks that
  credentials are redacted. They are not real, and `example.invalid` never resolves.
- The Kotlin app re-recorded `git/` with a Gradle flag from generated repositories (`RecordFixturesTest`).
  The recorder is not imported; the Rust test builder is S0-4, and recording a new case is a task of its own.
- The Git version that recorded them is not noted in the source. Parsers should not depend on it; CI runs
  against Git 2.38 and the latest.

# Contributing to `geokit`

Thank you for your interest in improving `geokit`!

## Development Setup

1. Install [Rust](https://rustup.rs/) (stable toolchain).
2. Clone the repository and run tests:

```bash
git clone https://github.com/Penguncisurga/Geokit.git
cd Geokit
cargo test
```

## Code Quality Checks

Before opening a Pull Request, please ensure all checks pass:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The ArcGIS Pro runner lives in `scripts/arcpy_runner/` as numbered parts (`01_core.py`, `02_vector_layout.py`, ...). They are not separate modules: the build joins them in name order into one script (`ARCPY_RUNNER_SCRIPT` in `src/engine/mod.rs`), so a name defined in one part is visible in the parts after it, and line numbers in a Pro traceback count through the joined script. Keep each part under 800 lines; a new part needs its file name in `ARCPY_RUNNER_PARTS` and the `concat!` list (a test checks both). `tests/python_runner_checks.py` joins the parts the same way before its checks.

If you modify `scripts/arcpy_runner/*.py` or `scripts/arcmap_runner.py`, verify syntax compatibility:
- `scripts/arcpy_runner/*.py` joined must be valid **Python 3** (ArcGIS Pro).
- `scripts/arcmap_runner.py` must remain valid **Python 2.7** (ArcGIS Desktop / ArcMap 10.x).

## Commit Messages

We follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:`, `chore:`, `test:`).

## Reporting Bugs

Please use the GitHub Bug Report template and include the output of `geokit doctor` so issues can be reproduced quickly.

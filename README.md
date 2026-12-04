# Vector

A small native Windows app for goals, tasks and daily effort. Rust + egui, local SQLite, no network.

## Run and test

```
cargo run          # debug build; keeps a console for panics
cargo test
cargo clippy --all-targets -- -D warnings
```

## Release build

```
cargo build --release
```

The result is a single file, `target\release\vector.exe` (no console window, icon embedded).

- Needs the stable Rust toolchain with the MSVC target and Visual Studio Build Tools.
- The Windows SDK (`rc.exe`) embeds the icon in the exe. Without it the build still succeeds and prints a warning.
- Every push to `main` also builds the exe in CI; download it from the run's artifacts.

## Data

Everything is stored in `%APPDATA%\Vector\vector.db` (SQLite). Window size, position and the pin setting are in `%APPDATA%\Vector\data\app.ron`. Only one copy of the app runs at a time; starting a second one brings the first to the front.

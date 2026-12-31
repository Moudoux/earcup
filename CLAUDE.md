# earcup

A Rust CLI that reads, backs up and changes the settings of Sony WH-1000XM headphones over Bluetooth. Public repo, MIT.
`docs/PLAN.md` is the design source of truth, with the protocol: read it before changing anything about messages, and
update it when a decision changes.

## Commands

- `just check`: what CI runs (rustfmt, clippy `-D warnings`, tests, `cargo audit`).
- `just test`: unit tests, and `tests/headset.rs`, a fake headset with the replies recorded in `tests/data/`.
- `just run status`, `just run --trace`: against the headset that is connected. Reading is harmless.
- `just kde-test`: builds the page for System Settings (`kde/`) and tests it with a fake `earcup`. `just kde-run` opens it.
- `just arch-build`, `just kde-arch-build`: the Arch packages of the command and of the page.

## Invariants (never break these)

- **Two closed lists.** Questions are made in `src/query.rs` only, from GET commands only. Changes are made in
  `src/change.rs` only, from the list in PLAN.md section 4. The user agrees to every addition.
- **Read back every change** and compare it. One that didn't stick is an error.
- **No raw-bytes command, ever.** Factory reset (`f8 09 01`) shares its command byte with ordinary settings, and firmware
  updates are a few bytes away.
- **Never guess a value or layout.** Take it from a source or a measurement and note which in PLAN.md. Unknown values are
  shown as bytes.
- **Match general settings by name,** not number: they differ between models.
- **A backup is complete or not made,** and never replaces a file.
- `unsafe` stays in `src/bluetooth.rs`.
- **Never `eprintln!`:** it panics when nobody reads stderr, halfway through a change. Use `note!`.
- **No protocol in `kde/`:** the page only runs `earcup` and reads its JSON.

## Working rules

- Ask before sending the headset anything that changes a setting, and make sure a backup exists.
- Gadgetbridge is AGPL: read it, don't copy it. Code or tables from MIT projects go in `THIRD-PARTY.md`.
- Recordings in `tests/data/` are public: no serial numbers, addresses, device names or track titles.
- Few dependencies; ask before adding one. No crate versions younger than 7 days.
- The version is in `Cargo.toml`, both `PKGBUILD`s in `dist/` and `kde/CMakeLists.txt`; CI checks that they agree.
- Never use sudo. Installing on the user's machines goes through `~/Documents/Code/system-config`.
- Commit or push only when asked. British spelling, plain English.

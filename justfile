# earcup. `just` lists the recipes.

release := "target/x86_64-unknown-linux-gnu/release"

default:
    @just --list

# What CI runs
check: lint test audit

# rustfmt and clippy
lint:
    cargo fmt --check
    cargo clippy --all-targets --locked -- -D warnings

# Unit tests, and the fake headset with recorded replies. Needs no Bluetooth.
test:
    cargo test --locked

# Known vulnerabilities and unmaintained crates
audit:
    cargo audit -D warnings

# Build the static release binary
build:
    cargo build --release --locked

# Run a release build against the connected headset
run *args: build
    {{ release }}/earcup {{ args }}

# Build the Arch package (dist/arch/PKGBUILD) without installing it
arch-build:
    cd dist/arch && makepkg -f

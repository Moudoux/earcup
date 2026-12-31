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

kde := "target/kde"

# Build the page for KDE's System Settings (kde/)
kde-build:
    cmake -S kde -B {{ kde }} -G Ninja
    cmake --build {{ kde }}

# Test the page with a fake `earcup`. Needs no Bluetooth and opens no window.
kde-test: kde-build
    ctest --test-dir {{ kde }} --output-on-failure

# Open the page from the build folder, against the connected headset
kde-run: build kde-build
    PATH="$PWD/{{ release }}:$PATH" kcmshell6 "$PWD/{{ kde }}/bin/plasma/kcms/systemsettings/kcm_earcup.so"

# Build the page's Arch package (dist/arch-kde/PKGBUILD) without installing it. Doesn't need `earcup` installed.
kde-arch-build:
    cd dist/arch-kde && makepkg -fd

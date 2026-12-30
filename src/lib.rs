//! Reads and changes the settings of Sony headphones over Bluetooth. See `docs/PLAN.md`.

/// Prints a line on stderr. `eprintln!` panics if nobody reads it any more, which would stop earcup
/// halfway through its changes, such as when the window that started it is closed.
#[macro_export]
macro_rules! note {
    ($($text:tt)*) => {{
        let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{}\n", format_args!($($text)*)));
    }};
}

pub mod apply;
pub mod backup;
pub mod bluetooth;
pub mod change;
pub mod failure;
pub mod frame;
pub mod functions;
pub mod query;
pub mod readout;
pub mod restore;
pub mod session;
pub mod settings;
pub mod status;

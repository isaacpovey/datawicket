use std::io::{self, Write};

fn main() -> io::Result<()> {
    writeln!(
        io::stdout(),
        "{} {}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    )
}

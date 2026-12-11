//! Mox binary entry point.

use clap::Parser as _;

use mox::cli::{self, Cli};

fn main() {
    let cli = Cli::parse();
    std::process::exit(cli::run(cli));
}

//! STT helper process for mox.
//!
//! Owns **only** the speech-recognition side: Silero VAD, speech
//! segmentation, whisper.cpp inference and the whisper model lifecycle. It
//! never links llama.cpp, so its `ggml` copy can never collide with the
//! translation engine's copy in the main process.
//!
//! The helper is not a public API. It is started by `mox` with an inherited
//! socket path and an authentication token, accepts exactly one client, and
//! exits when that client disconnects, when its stdin pipe closes (the parent
//! process died), or when the heartbeat goes silent.

#![forbid(unsafe_code)]

mod args;
mod server;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match args::HelperArgs::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("mox-stt-helper: {error}");
            eprintln!("{}", args::HelperArgs::usage());
            return ExitCode::from(2);
        }
    };
    match server::run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mox-stt-helper: {error}");
            ExitCode::FAILURE
        }
    }
}

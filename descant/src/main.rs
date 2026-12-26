#![forbid(unsafe_code)]
use descant::{
    audio_processing::runtime::run_dsc,
    cli::{CliErr, USAGE, parse_args},
};
use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args_os().nth(1) {
        Some(word) if word == "server" => return server(),
        Some(word) if word == "vis" => {
            return descant_vis::player::main(std::env::args_os().skip(2));
        }
        _ => {}
    }
    let options = match parse_args(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(CliErr::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("Error: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match run_dsc(&options) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `dsc server ARGS`: runs `dsc-server ARGS`, the web UI's server. It is
/// its own binary (the `descant_server` crate) so the web stack stays out of
/// Descant's build; it is looked for next to this binary, then on `PATH`.
fn server() -> ExitCode {
    use std::os::unix::process::CommandExt;
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("dsc-server")))
        .filter(|p| p.is_file());
    let program = sibling.unwrap_or_else(|| "dsc-server".into());
    // only returns if the exec failed
    let error = std::process::Command::new(&program)
        .args(std::env::args_os().skip(2))
        .exec();
    eprintln!(
        "Error: could not run {}: {error}\n\
         `dsc server` needs the dsc-server binary: build it with\n\
         `cargo build --release -p descant_server` (or a workspace `cargo build --release`)",
        program.display()
    );
    ExitCode::FAILURE
}

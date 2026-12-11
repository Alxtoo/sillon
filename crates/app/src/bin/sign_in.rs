#![windows_subsystem = "windows"]

use std::{io::Write, process::ExitCode};
use ytm_app::login::{self, LoginOutcome};
use ytm_app_runtime::profile::Options;

fn main() -> ExitCode {
    let Ok(options) = Options::parse(std::env::args_os().skip(1)) else {
        return ExitCode::from(2);
    };
    if !matches!(options.sign_in(), Ok(true)) {
        return ExitCode::from(2);
    }
    let Ok(paths) = options.paths() else {
        return ExitCode::from(2);
    };
    let _log = ytm_core::logging::init(&paths.log_dir()).ok();
    match login::run(&paths.login_profiles_dir()) {
        Ok(LoginOutcome::SignedIn(jar)) => {
            let written = serde_json::to_vec(&jar).ok().is_some_and(|mut json| {
                json.push(b'\n');
                std::io::stdout().lock().write_all(&json).is_ok()
            });
            ExitCode::from(if written { 0 } else { 2 })
        }
        Ok(LoginOutcome::Cancelled) => ExitCode::from(1),
        Err(_) => {
            tracing::error!("The sign-in window failed.");
            ExitCode::from(2)
        }
    }
}

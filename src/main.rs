// Release builds are a GUI app with no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{ffi::OsString, time::Duration};

use quillcord::{
    Result,
    ui::{self, AppWindow, UiAction, UiHandle},
};
use slint::ComponentHandle;
use tokio::sync::mpsc;

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Run,
    Version,
}

fn main() -> Result<()> {
    if cli_command_from_args(std::env::args_os().skip(1)) == CliCommand::Version {
        println!("quillcord {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    install_rustls_crypto_provider();

    // Two workers are plenty for one gateway connection and REST calls, and
    // keep idle thread stacks out of the memory budget.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("quillcord-worker")
        .enable_all()
        .build()
        .map_err(|source| quillcord::AppError::Runtime { source })?;

    // Slint owns the main thread; the Discord client lives on tokio.
    let window = AppWindow::new().map_err(ui_error)?;
    let (actions_tx, actions_rx) = mpsc::unbounded_channel();
    ui::connect_actions(&window, actions_tx.clone());

    let ui_handle = UiHandle::new(&window);
    let app = runtime.spawn(async move {
        let result = quillcord::app::run(ui_handle, actions_rx).await;
        if let Err(error) = &result {
            quillcord::logging::error("app", format!("fatal: {error}"));
        }
        // The backend only stops on quit or a fatal error; either way, close.
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
        result
    });

    // Closing the window quits (PLAN.md: no tray icon).
    window.run().map_err(ui_error)?;
    let _ = actions_tx.send(UiAction::Quit);

    let result = runtime.block_on(async {
        match tokio::time::timeout(Duration::from_secs(4), app).await {
            Ok(Ok(result)) => result,
            Ok(Err(join_error)) => {
                quillcord::logging::error("app", format!("app task failed: {join_error}"));
                Ok(())
            }
            Err(_) => {
                quillcord::logging::error("app", "app did not shut down in time");
                Ok(())
            }
        }
    });
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

fn ui_error(error: impl std::fmt::Display) -> quillcord::AppError {
    quillcord::AppError::Ui {
        message: error.to_string(),
    }
}

fn cli_command_from_args(args: impl IntoIterator<Item = OsString>) -> CliCommand {
    match args
        .into_iter()
        .next()
        .and_then(|arg| arg.into_string().ok())
    {
        Some(arg) if arg == "--version" => CliCommand::Version,
        _ => CliCommand::Run,
    }
}

fn install_rustls_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::{CliCommand, cli_command_from_args};

    #[test]
    fn cli_command_maps_arguments_to_commands() {
        for (args, expected) in [
            (vec!["--version".into()], CliCommand::Version),
            (vec![], CliCommand::Run),
            (vec!["--unknown".into()], CliCommand::Run),
        ] {
            assert_eq!(cli_command_from_args(args.clone()), expected, "{args:?}");
        }
    }
}

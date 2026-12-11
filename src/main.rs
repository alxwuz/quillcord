// Release builds are GUI apps: no console window opens next to Quillcord.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use concord::{App, AppError, Result, gui, logging};

fn main() -> Result<()> {
    install_rustls_crypto_provider();

    if let Some(seconds) = bench_seconds(std::env::args().skip(1)) {
        return gui::bench::run(seconds);
    }

    // Slint must own the main thread; the async app gets its own.
    let window = gui::create_window()?;
    let app = std::thread::spawn(|| {
        let result = tokio::runtime::Runtime::new()
            .map_err(AppError::from)
            .and_then(|runtime| runtime.block_on(App::new().run()));
        match &result {
            Ok(()) | Err(AppError::LoginCancelled) => {
                let _ = slint::quit_event_loop();
            }
            // Keep the window open so the error can be read.
            Err(error) => {
                logging::error("app", error.log_detail());
                gui::show_fatal_error(error);
            }
        }
        result
    });
    slint::ComponentHandle::run(&window)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    match app.join() {
        Ok(Err(AppError::LoginCancelled)) | Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(std::io::Error::other("the app thread panicked").into()),
    }
}

/// `--bench-idle <seconds>`: the offline memory benchmark CI runs.
fn bench_seconds(mut args: impl Iterator<Item = String>) -> Option<u64> {
    (args.next()? == "--bench-idle").then(|| args.next()?.parse().ok())?
}

fn install_rustls_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::bench_seconds;

    #[test]
    fn bench_flag_needs_a_number_of_seconds() {
        let args = |list: &[&str]| {
            list.iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .into_iter()
        };
        assert_eq!(bench_seconds(args(&["--bench-idle", "75"])), Some(75));
        assert_eq!(bench_seconds(args(&["--bench-idle"])), None);
        assert_eq!(bench_seconds(args(&["--bench-idle", "soon"])), None);
        assert_eq!(bench_seconds(args(&[])), None);
    }
}

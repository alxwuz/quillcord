mod command_dispatch;
mod command_loop;
mod credentials;
mod gateway_commands;
mod history_commands;
mod inbox_commands;
mod media_adapters;
mod media_commands;
mod message_commands;
mod notification_commands;
mod read_state_commands;
mod session;
mod session_commands;
mod shutdown;
mod user_commands;
mod voice_commands;

use tokio::sync::mpsc;

use crate::{
    DiscordClient, Result, config,
    discord::DiscordAuthSession,
    logging,
    ui::{UiAction, UiHandle},
    version_check,
};

use self::{
    command_loop::start_command_loop,
    credentials::resolve_token,
    session::{Session, SessionExit},
    shutdown::shutdown_gateway,
};

/// Runs the Discord side of Quillcord on tokio: log in, connect, then serve
/// the window until it closes. Returns when the user quits.
pub async fn run(ui: UiHandle, mut actions: mpsc::UnboundedReceiver<UiAction>) -> Result<()> {
    if load_app_options().updates.check_for_updates {
        spawn_update_check(ui.clone());
    }

    loop {
        let (fingerprint, http) = crate::discord::load_client_fingerprint_and_http().await?;
        let auth_session = DiscordAuthSession::with_http(fingerprint, http);
        let Some(resolved_token) = resolve_token(auth_session.clone(), &ui, &mut actions).await?
        else {
            return Ok(());
        };
        for warning in &resolved_token.warnings {
            logging::error("app", warning);
        }

        let client = DiscordClient::new_with_auth_session(resolved_token.token, auth_session)?;
        let effects = client.take_effects();
        let snapshots = client.subscribe_snapshots();
        let (commands_tx, commands_rx) = mpsc::channel(64);
        let app_options = load_app_options();
        client.configure_safety(app_options.safety);
        // Rich Presence and the voice export socket are out of scope (PLAN.md).
        client.set_voice_export_enabled(false);
        let gateway_task = client.start_gateway(false);
        let command_task = start_command_loop(client.clone(), commands_rx);

        ui.show_main();
        let exit = Session::new(client.clone(), commands_tx, ui.clone())
            .run(effects, snapshots, &mut actions)
            .await;

        command_task.abort();
        shutdown_gateway(&client, gateway_task).await;
        match exit {
            SessionExit::Quit => return Ok(()),
            SessionExit::SignedOut => {
                if crate::token_store::env_token().is_some() {
                    // Re-resolving would read the same QUILLCORD_TOKEN again.
                    return Ok(());
                }
            }
        }
    }
}

fn load_app_options() -> config::AppOptions {
    match config::load_options_with_warnings() {
        Ok((options, warnings)) => {
            for warning in warnings {
                logging::error("config", warning);
            }
            options
        }
        Err(error) => {
            logging::error("config", format!("failed to load config: {error}"));
            config::AppOptions::default()
        }
    }
}

fn spawn_update_check(ui: UiHandle) {
    tokio::spawn(async move {
        match version_check::check_latest_version().await {
            Ok(Some(latest_version)) => {
                logging::debug(
                    "version",
                    format!("Quillcord {latest_version} is available"),
                );
                ui.set_update_available(latest_version);
            }
            Ok(None) => {}
            Err(error) => {
                logging::debug("version", format!("latest version check failed: {error}"))
            }
        }
    });
}

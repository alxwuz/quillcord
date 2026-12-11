use tokio::sync::mpsc;

use crate::{
    DiscordClient, Result, config,
    discord::{
        DiscordAuthSession,
        qr_auth::{self, QrEvent},
        validate_token_header,
    },
    error::AppError,
    logging, token_store,
    ui::{UiAction, UiHandle},
};

pub(super) struct ResolvedToken {
    pub(super) token: String,
    pub(super) warnings: Vec<String>,
}

/// Find a usable token: `QUILLCORD_TOKEN`, then the saved one, then a QR login
/// in the window. `None` means the user closed the window while logging in.
pub(super) async fn resolve_token(
    auth_session: DiscordAuthSession,
    ui: &UiHandle,
    actions: &mut mpsc::UnboundedReceiver<UiAction>,
) -> Result<Option<ResolvedToken>> {
    let mut login_notice = None;
    let mut post_login_warnings = Vec::new();

    if let Some(token) = token_store::env_token() {
        validate_token_header(&token)?;
        if let Err(error) = validate_token_with_discord(&token, auth_session.clone()).await {
            match error {
                AppError::DiscordTokenRejected => return Err(AppError::DiscordTokenRejected),
                error => post_login_warnings.push(format!(
                    "QUILLCORD_TOKEN could not be verified: {error}; continuing with it for this session"
                )),
            }
        }
        return Ok(Some(ResolvedToken {
            token,
            warnings: post_login_warnings,
        }));
    }

    let credential_store = match config::load_options() {
        Ok(options) => options.credentials.store,
        Err(error) => {
            let warning = format!(
                "config could not be loaded for credential settings: {error}; using auto credential storage"
            );
            login_notice =
                Some("Credential storage is unavailable; token may not be saved.".to_owned());
            post_login_warnings.push(warning);
            config::CredentialStoreMode::default()
        }
    };

    match load_token_from_store(credential_store).await {
        Ok(Some(token)) => {
            if let Err(error) = validate_token_header(&token) {
                report_login_error(
                    &mut login_notice,
                    format!("saved Discord token is invalid: {error}; log in again"),
                    "Your saved login is invalid. Scan the code to log in again.",
                );
                delete_rejected_saved_token(credential_store, &mut post_login_warnings).await;
            } else if let Err(error) =
                validate_token_with_discord(&token, auth_session.clone()).await
            {
                match error {
                    AppError::DiscordTokenRejected => {
                        report_login_error(
                            &mut login_notice,
                            "saved Discord token was rejected by Discord; log in again",
                            "Discord ended your saved login. Scan the code to log in again.",
                        );
                        delete_rejected_saved_token(credential_store, &mut post_login_warnings)
                            .await;
                    }
                    error => report_login_error(
                        &mut login_notice,
                        format!("saved Discord token could not be verified: {error}; log in again"),
                        "Could not verify the saved token with Discord; log in again.",
                    ),
                }
            } else {
                return Ok(Some(ResolvedToken {
                    token,
                    warnings: post_login_warnings,
                }));
            }
        }
        Ok(None) => {}
        Err(error) => {
            let warning = format!("credential store unavailable: {error}; log in for this session");
            login_notice =
                Some("Credential storage is unavailable; token may not be saved.".to_owned());
            post_login_warnings.push(warning);
        }
    }

    let token = loop {
        // The login screen shows this notice for one attempt. A successful
        // attempt drops it instead of carrying the error into the main view.
        let Some(token) =
            prompt_qr_login(login_notice.take(), auth_session.clone(), ui, actions).await
        else {
            return Ok(None);
        };
        if let Err(error) = validate_token_header(&token) {
            report_login_error(
                &mut login_notice,
                format!("QR login returned an invalid token: {error}"),
                "Discord sent back an unusable login. Scan the new code to try again.",
            );
            continue;
        }
        ui.set_login_status("Checking your login…");
        match validate_token_with_discord(&token, auth_session.clone()).await {
            Ok(()) => break token,
            Err(AppError::DiscordTokenRejected) => {
                report_login_error(
                    &mut login_notice,
                    "QR login token was rejected by Discord",
                    "Discord rejected that login. Scan the new code to try again.",
                );
            }
            Err(error) => {
                report_login_error(
                    &mut login_notice,
                    format!("QR login token could not be verified: {error}"),
                    "Could not check the login with Discord. Scan the new code to try again.",
                );
            }
        }
    };
    match save_token_to_store(token.clone(), credential_store).await {
        Ok(token_store::TokenSaveLocation::PlaintextFile)
            if credential_store == config::CredentialStoreMode::Auto =>
        {
            post_login_warnings.push(
                "system keychain is unavailable; token was saved to the plaintext fallback credential store"
                    .to_owned(),
            );
        }
        Ok(_) => {}
        Err(error) => post_login_warnings.push(format!("token was not saved: {error}")),
    }

    Ok(Some(ResolvedToken {
        token,
        warnings: post_login_warnings,
    }))
}

/// Run one QR remote-auth attempt in the window. Restarts with a fresh code
/// when the phone cancels or the code expires. `None` means the window closed.
async fn prompt_qr_login(
    notice: Option<String>,
    auth_session: DiscordAuthSession,
    ui: &UiHandle,
    actions: &mut mpsc::UnboundedReceiver<UiAction>,
) -> Option<String> {
    let mut notice = notice;
    loop {
        ui.clear_qr();
        ui.show_login("Getting a login code from Discord…", notice.take());
        let (events_tx, mut events) = mpsc::channel(16);
        let task = qr_auth::spawn_with_auth_session(auth_session.clone(), events_tx);
        // Once a code is on screen, our own wording replaces the backend's.
        let mut code_shown = false;
        let outcome = loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(QrEvent::Status(status)) => {
                        if !code_shown {
                            ui.set_login_status(status);
                        }
                    }
                    Some(QrEvent::QrBitmap(bitmap)) => {
                        code_shown = true;
                        ui.set_qr(bitmap);
                        ui.set_login_status("Waiting for you to scan the code…");
                    }
                    Some(QrEvent::UserPending { username, discriminator }) => {
                        let name = if discriminator == "0" {
                            username
                        } else {
                            format!("{username}#{discriminator}")
                        };
                        ui.show_qr_scanned();
                        ui.set_login_status(format!("Confirm the login on your phone, {name}."));
                    }
                    Some(QrEvent::Token(token)) => break Ok(token),
                    Some(QrEvent::Cancelled) => {
                        break Err("Login was cancelled on your phone. Scan the new code to try again.".to_owned());
                    }
                    Some(QrEvent::Failed(reason)) => {
                        logging::error("login", format!("QR login failed: {reason}"));
                        break Err(format!("QR login failed: {reason}"));
                    }
                    None => break Err("QR login stopped unexpectedly.".to_owned()),
                },
                action = actions.recv() => {
                    if matches!(action, None | Some(UiAction::Quit)) {
                        task.abort();
                        return None;
                    }
                }
            }
        };
        match outcome {
            Ok(token) => {
                let _ = task.await;
                return Some(token);
            }
            Err(message) => {
                notice = Some(message);
                // Avoid hammering Discord if remote auth keeps failing.
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
}

fn report_login_error(
    login_notice: &mut Option<String>,
    detail: impl AsRef<str>,
    notice: impl Into<String>,
) {
    logging::error("app", detail.as_ref());
    *login_notice = Some(notice.into());
}

async fn validate_token_with_discord(token: &str, auth_session: DiscordAuthSession) -> Result<()> {
    DiscordClient::new_with_auth_session(token.to_owned(), auth_session)?
        .validate_token_authentication()
        .await
}

async fn load_token_from_store(store: config::CredentialStoreMode) -> Result<Option<String>> {
    tokio::task::spawn_blocking(move || token_store::load_token(store))
        .await
        .map_err(|source| AppError::CredentialStoreTask { source })?
}

async fn save_token_to_store(
    token: String,
    store: config::CredentialStoreMode,
) -> Result<token_store::TokenSaveLocation> {
    tokio::task::spawn_blocking(move || token_store::save_token(&token, store))
        .await
        .map_err(|source| AppError::CredentialStoreTask { source })?
}

async fn delete_token_from_store(store: config::CredentialStoreMode) -> Result<()> {
    tokio::task::spawn_blocking(move || token_store::delete_token(store))
        .await
        .map_err(|source| AppError::CredentialStoreTask { source })?
}

async fn delete_rejected_saved_token(
    store: config::CredentialStoreMode,
    warnings: &mut Vec<String>,
) {
    if let Err(error) = delete_token_from_store(store).await {
        warnings.push(format!(
            "rejected saved token could not be deleted: {error}"
        ));
    }
}

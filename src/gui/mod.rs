//! Slint desktop UI. The Slint event loop owns the main thread; the async app
//! (login, gateway, commands) runs on a Tokio thread and talks to the window
//! through this module.

pub mod bench;
mod view;

use std::{sync::OnceLock, time::Duration};

use slint::{ComponentHandle, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use tokio::sync::{Mutex, mpsc, watch};

use self::view::{Selection, View};
use crate::{
    DiscordClient, Result,
    config::AppOptions,
    discord::{
        AppCommand, AppEvent, DiscordAuthSession, Id, SequencedAppEvent, SnapshotRevision,
        marker::{ChannelMarker, GuildMarker},
        qr_auth::{self, QrEvent},
    },
    error::AppError,
    logging,
};

slint::include_modules!();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DashboardExit {
    Quit,
    SignOut,
}

enum UiEvent {
    Closed,
    RetryLogin,
    SelectGuild(String),
    SelectChannel(String),
    Send(String),
    SignOut,
}

struct Bridge {
    window: slint::Weak<AppWindow>,
    events: Mutex<mpsc::UnboundedReceiver<UiEvent>>,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Bursts of gateway events (presence, typing) rebuild the view at most this often.
const SNAPSHOT_DEBOUNCE: Duration = Duration::from_millis(50);

/// Creates the window. Call once, on the main thread, before the app starts.
pub fn create_window() -> Result<AppWindow> {
    let window = AppWindow::new().map_err(ui_error)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let sender = |make: fn(String) -> UiEvent| {
        let tx = tx.clone();
        move |value: slint::SharedString| {
            let _ = tx.send(make(value.into()));
        }
    };
    window.on_select_guild(sender(UiEvent::SelectGuild));
    window.on_select_channel(sender(UiEvent::SelectChannel));
    window.on_send(sender(UiEvent::Send));
    let simple = |event: fn() -> UiEvent| {
        let tx = tx.clone();
        move || {
            let _ = tx.send(event());
        }
    };
    window.on_retry_login(simple(|| UiEvent::RetryLogin));
    window.on_sign_out(simple(|| UiEvent::SignOut));
    let on_close = simple(|| UiEvent::Closed);
    window.window().on_close_requested(move || {
        on_close();
        slint::CloseRequestResponse::HideWindow
    });
    let bridge = Bridge {
        window: window.as_weak(),
        events: Mutex::new(rx),
    };
    if BRIDGE.set(bridge).is_err() {
        return Err(ui_error("the window was already created"));
    }
    Ok(window)
}

/// Shows `error` in the window. For when the app thread stops with an error.
pub fn show_fatal_error(error: &AppError) {
    let message = format!("Quillcord stopped: {error}");
    with_window(move |window| {
        window.set_login_status(message.clone().into());
        window.set_status(message.into());
    });
}

pub(crate) async fn prompt_login_with_auth_session(
    notice: Option<String>,
    auth_session: DiscordAuthSession,
) -> Result<String> {
    let notice = notice.unwrap_or_default();
    with_window(move |window| {
        window.set_logged_in(false);
        window.set_login_notice(notice.into());
    });
    loop {
        set_login(None, "Starting QR login…", false);
        let (tx, mut rx) = mpsc::channel(8);
        let _qr_task = AbortOnDrop(qr_auth::spawn_with_auth_session(auth_session.clone(), tx));
        let failure = loop {
            tokio::select! {
                event = rx.recv() => match event {
                    Some(QrEvent::Token(token)) => return Ok(token),
                    Some(QrEvent::Status(status)) => set_login(None, &status, false),
                    Some(QrEvent::QrBitmap(bitmap)) => {
                        set_login(Some(qr_image(&bitmap)), "Waiting for you to scan the code…", false);
                    }
                    Some(QrEvent::UserPending { username, discriminator }) => {
                        let name = if discriminator.is_empty() || discriminator == "0" {
                            username
                        } else {
                            format!("{username}#{discriminator}")
                        };
                        set_login(None, &format!("Confirm the login on your phone ({name})."), false);
                    }
                    Some(QrEvent::Cancelled) => break "The login was cancelled on your phone.".to_owned(),
                    Some(QrEvent::Failed(error)) => break format!("QR login failed: {error}"),
                    None => break "QR login stopped.".to_owned(),
                },
                event = next_ui_event() => {
                    if matches!(event, UiEvent::Closed) {
                        return Err(AppError::LoginCancelled);
                    }
                }
            }
        };
        logging::error("login", &failure);
        set_login(None, &failure, true);
        loop {
            match next_ui_event().await {
                UiEvent::RetryLogin => break,
                UiEvent::Closed => return Err(AppError::LoginCancelled),
                _ => {}
            }
        }
    }
}

pub(crate) async fn run_with_options(
    mut effects: mpsc::Receiver<SequencedAppEvent>,
    mut snapshots: watch::Receiver<SnapshotRevision>,
    commands: mpsc::Sender<AppCommand>,
    client: DiscordClient,
    _options: AppOptions,
    config_warnings: Vec<String>,
) -> Result<DashboardExit> {
    for warning in &config_warnings {
        logging::error("config", warning);
    }
    let mut selection = Selection::default();
    let mut shown: Option<View> = None;
    let mut status = String::new();
    let mut force_scroll = true;
    with_window(|window| window.set_logged_in(true));

    loop {
        let state = client.current_discord_snapshot().to_state();
        if selection.channel.is_none() {
            // Open the DM list's newest conversation once READY has arrived.
            if let Some(channel) = view::first_openable_channel(&state, selection.guild) {
                open_channel(&commands, &mut selection, channel).await;
                force_scroll = true;
            }
        }
        if let Some(channel_id) = client.next_message_history_request(selection.channel, false) {
            let command = AppCommand::LoadMessageHistory {
                channel_id,
                before: None,
            };
            if commands.send(command).await.is_err() {
                client.mark_message_history_request_failed(channel_id);
            }
        }
        let next = view::build(&state, selection);
        if shown.as_ref() != Some(&next) || force_scroll {
            let to_window = next.clone();
            let scroll = force_scroll;
            with_window(move |window| apply_view(window, to_window, scroll));
            shown = Some(next);
            force_scroll = false;
        }

        tokio::select! {
            changed = snapshots.changed() => {
                if changed.is_err() {
                    return Ok(DashboardExit::Quit);
                }
                tokio::time::sleep(SNAPSHOT_DEBOUNCE).await;
            }
            Some(effect) = effects.recv() => {
                match effect.event {
                    AppEvent::SignedOut => return Ok(DashboardExit::SignOut),
                    AppEvent::GatewayError { message } => status = message,
                    AppEvent::UpdateAvailable { latest_version } => {
                        status = format!("Quillcord {latest_version} is available on GitHub.");
                    }
                    AppEvent::GatewayReidentified => {
                        if let Some(channel) = selection.channel {
                            // A fresh session drops channel subscriptions and misses messages.
                            subscribe(&commands, selection.guild, channel).await;
                            let _ = commands.send(AppCommand::RefreshMessageHistory { channel_id: channel }).await;
                        }
                    }
                    _ => continue,
                }
                let shown_status = status.clone();
                with_window(move |window| window.set_status(shown_status.into()));
            }
            event = next_ui_event() => match event {
                UiEvent::Closed => return Ok(DashboardExit::Quit),
                UiEvent::RetryLogin => {}
                UiEvent::SignOut => {
                    let _ = commands.send(AppCommand::SignOut).await;
                }
                UiEvent::SelectGuild(id) => {
                    selection.guild = view::parse_id(&id);
                    selection.channel = None;
                    let _ = commands.send(AppCommand::SetSelectedGuild { guild_id: selection.guild }).await;
                    if let Some(channel) = view::first_openable_channel(&state, selection.guild) {
                        open_channel(&commands, &mut selection, channel).await;
                    }
                    force_scroll = true;
                }
                UiEvent::SelectChannel(id) => {
                    if let Some(channel) = view::parse_id(&id) {
                        open_channel(&commands, &mut selection, channel).await;
                        force_scroll = true;
                    }
                }
                UiEvent::Send(text) => {
                    if let Some(channel_id) = selection.channel
                        && !text.trim().is_empty()
                    {
                        let command = AppCommand::SendMessage {
                            channel_id,
                            nonce: crate::discord::next_message_nonce(),
                            content: text,
                            reply_to: None,
                            attachments: Vec::new(),
                        };
                        let _ = commands.send(command).await;
                        force_scroll = true;
                    }
                }
            },
        }
    }
}

async fn open_channel(
    commands: &mpsc::Sender<AppCommand>,
    selection: &mut Selection,
    channel: Id<ChannelMarker>,
) {
    selection.channel = Some(channel);
    let _ = commands
        .send(AppCommand::SetSelectedMessageChannel {
            channel_id: Some(channel),
        })
        .await;
    subscribe(commands, selection.guild, channel).await;
}

async fn subscribe(
    commands: &mpsc::Sender<AppCommand>,
    guild: Option<Id<GuildMarker>>,
    channel_id: Id<ChannelMarker>,
) {
    let command = match guild {
        Some(guild_id) => AppCommand::SubscribeGuildChannel {
            guild_id,
            channel_id,
        },
        None => AppCommand::SubscribeDirectMessage { channel_id },
    };
    let _ = commands.send(command).await;
}

fn apply_view(window: &AppWindow, view: View, force_scroll: bool) {
    let stick = force_scroll || window.invoke_messages_at_bottom();
    let message_count_changed = window.get_messages().row_count() != view.messages.len();
    window.set_guilds(rows(view.guilds, |g| GuildRow {
        id: g.id.into(),
        name: g.name.into(),
        initials: g.initials.into(),
    }));
    window.set_channels(rows(view.channels, |c| ChannelRow {
        id: c.id.into(),
        label: c.label.into(),
        header: c.header,
        openable: c.openable,
    }));
    window.set_messages(rows(view.messages, |m| MessageRow {
        author: m.author.into(),
        time: m.time.into(),
        content: m.content.into(),
    }));
    window.set_selected_guild(view.selected_guild.into());
    window.set_selected_channel(view.selected_channel.into());
    window.set_channel_title(view.channel_title.into());
    window.set_user_name(view.user_name.into());
    if stick && (force_scroll || message_count_changed) {
        window.invoke_scroll_messages_to_bottom();
    }
}

fn rows<T, R: Clone + 'static>(items: Vec<T>, convert: impl FnMut(T) -> R) -> ModelRc<R> {
    ModelRc::new(VecModel::from(
        items.into_iter().map(convert).collect::<Vec<_>>(),
    ))
}

fn set_login(qr: Option<SharedPixelBuffer<Rgb8Pixel>>, status: &str, can_retry: bool) {
    let status = status.to_owned();
    with_window(move |window| {
        if let Some(qr) = qr {
            window.set_qr_code(slint::Image::from_rgb8(qr));
            window.set_has_qr(true);
        }
        if can_retry {
            window.set_has_qr(false);
        }
        window.set_login_status(status.into());
        window.set_can_retry_login(can_retry);
    });
}

/// One pixel per QR module; the window scales it up without smoothing.
fn qr_image(bitmap: &[Vec<bool>]) -> SharedPixelBuffer<Rgb8Pixel> {
    let height = bitmap.len();
    let width = bitmap.first().map_or(0, Vec::len);
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width as u32, height as u32);
    for (pixel, dark) in buffer
        .make_mut_slice()
        .iter_mut()
        .zip(bitmap.iter().flat_map(|row| {
            row.iter()
                .copied()
                .chain(std::iter::repeat(false))
                .take(width)
        }))
    {
        let value = if dark { 0 } else { 255 };
        *pixel = Rgb8Pixel::new(value, value, value);
    }
    buffer
}

fn with_window(update: impl FnOnce(&AppWindow) + Send + 'static) {
    if let Some(bridge) = BRIDGE.get() {
        let _ = bridge
            .window
            .upgrade_in_event_loop(move |window| update(&window));
    }
}

async fn next_ui_event() -> UiEvent {
    let Some(bridge) = BRIDGE.get() else {
        return UiEvent::Closed;
    };
    bridge
        .events
        .lock()
        .await
        .recv()
        .await
        .unwrap_or(UiEvent::Closed)
}

fn ui_error(error: impl std::fmt::Display) -> AppError {
    AppError::Io(std::io::Error::other(format!("window: {error}")))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::qr_image;

    #[test]
    fn qr_image_maps_dark_modules_to_black() {
        let image = qr_image(&[vec![true, false], vec![false, true]]);
        let pixels: Vec<u8> = image.as_slice().iter().map(|p| p.r).collect();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(pixels, [0, 255, 255, 0]);
    }
}

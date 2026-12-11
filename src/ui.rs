//! Slint front end. The window runs on the main thread; the Discord client runs
//! on tokio. [`UiHandle`] pushes plain data to the window, and [`UiAction`]s flow
//! back to the app loop through an unbounded channel.

use std::rc::Rc;

use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};
use tokio::sync::mpsc;

use crate::discord::{
    Id,
    marker::{ChannelMarker, GuildMarker},
};

slint::include_modules!();

/// What the user asked for in the window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiAction {
    SelectGuild(Id<GuildMarker>),
    SelectChannel(Id<ChannelMarker>),
    SendMessage(String),
    /// The window was closed.
    Quit,
}

/// Everything the main screen shows, built on the tokio side from a Discord
/// state snapshot. Only the parts that changed are pushed to the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MainView {
    pub user_name: String,
    pub connection_status: String,
    pub guilds: Vec<GuildItem>,
    pub selected_guild_id: String,
    pub guild_title: String,
    pub channels: Vec<ChannelItem>,
    pub selected_channel_id: String,
    pub channel_title: String,
    pub can_send: bool,
    pub chat_empty_text: String,
    pub messages: Vec<MessageItem>,
}

/// Cheap, cloneable, `Send` handle for updating the window from any thread.
#[derive(Clone)]
pub struct UiHandle {
    window: Weak<AppWindow>,
}

impl UiHandle {
    pub fn new(window: &AppWindow) -> Self {
        Self {
            window: window.as_weak(),
        }
    }

    fn update(&self, apply: impl FnOnce(&AppWindow) + Send + 'static) {
        // Fails only once the event loop has stopped, i.e. while quitting.
        let _ = self
            .window
            .upgrade_in_event_loop(move |window| apply(&window));
    }

    pub fn show_login(&self, status: impl Into<String>, error: Option<String>) {
        let status = status.into();
        self.update(move |window| {
            window.set_logged_in(false);
            window.set_login_status(status.into());
            window.set_login_error(error.unwrap_or_default().into());
        });
    }

    pub fn set_login_status(&self, status: impl Into<String>) {
        let status = status.into();
        self.update(move |window| window.set_login_status(status.into()));
    }

    pub fn clear_qr(&self) {
        self.update(|window| {
            window.set_qr_ready(false);
            window.set_qr_placeholder("Loading…".into());
        });
    }

    /// The phone scanned the code; hide it while the user confirms.
    pub fn show_qr_scanned(&self) {
        self.update(|window| {
            window.set_qr_ready(false);
            window.set_qr_placeholder("Scanned ✓".into());
        });
    }

    /// Show the remote-auth QR code. `bitmap` already includes its quiet zone;
    /// the window scales it up with nearest-neighbour sampling.
    pub fn set_qr(&self, bitmap: Vec<Vec<bool>>) {
        let height = bitmap.len();
        let width = bitmap.first().map_or(0, Vec::len);
        if width == 0 || height == 0 {
            return;
        }
        let mut pixels = Vec::with_capacity(width * height);
        for row in &bitmap {
            for x in 0..width {
                let dark = row.get(x).copied().unwrap_or(false);
                let value = if dark { 0 } else { 255 };
                pixels.push(Rgba8Pixel {
                    r: value,
                    g: value,
                    b: value,
                    a: 255,
                });
            }
        }
        self.update(move |window| {
            let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width as u32, height as u32);
            buffer.make_mut_slice().copy_from_slice(&pixels);
            window.set_qr_image(Image::from_rgba8(buffer));
            window.set_qr_ready(true);
        });
    }

    pub fn set_update_available(&self, version: String) {
        self.update(move |window| {
            window.set_update_notice(
                format!("Quillcord {version} is available on GitHub Releases.").into(),
            );
        });
    }

    pub fn show_main(&self) {
        self.update(|window| {
            window.set_logged_in(true);
            window.set_qr_ready(false);
            window.set_qr_image(Image::default());
        });
    }

    /// Push the parts of `next` that differ from `previous`.
    pub fn apply_main_view(&self, previous: &MainView, next: &MainView) {
        if previous == next {
            return;
        }
        let previous = previous.clone();
        let next = next.clone();
        // Jump to the newest message when the channel changes or one arrives.
        let scroll_to_bottom = previous.messages != next.messages
            && (previous.selected_channel_id != next.selected_channel_id
                || previous.messages.last().map(|m| &m.id) != next.messages.last().map(|m| &m.id));
        self.update(move |window| {
            if previous.user_name != next.user_name {
                window.set_user_name(next.user_name.into());
            }
            if previous.connection_status != next.connection_status {
                window.set_connection_status(next.connection_status.into());
            }
            if previous.guilds != next.guilds {
                window.set_guilds(vec_model(next.guilds));
            }
            if previous.selected_guild_id != next.selected_guild_id {
                window.set_selected_guild_id(next.selected_guild_id.into());
            }
            if previous.guild_title != next.guild_title {
                window.set_guild_title(next.guild_title.into());
            }
            if previous.channels != next.channels {
                window.set_channels(vec_model(next.channels));
            }
            if previous.selected_channel_id != next.selected_channel_id {
                window.set_selected_channel_id(next.selected_channel_id.into());
            }
            if previous.channel_title != next.channel_title {
                window.set_channel_title(next.channel_title.into());
            }
            if previous.can_send != next.can_send {
                window.set_can_send(next.can_send);
            }
            if previous.chat_empty_text != next.chat_empty_text {
                window.set_chat_empty_text(next.chat_empty_text.into());
            }
            if previous.messages != next.messages {
                window.set_messages(vec_model(next.messages));
                if scroll_to_bottom {
                    // Layout has to run before the list knows its new height.
                    let weak = window.as_weak();
                    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                        if let Some(window) = weak.upgrade() {
                            window.invoke_scroll_messages_to_bottom();
                        }
                    });
                }
            }
        });
    }
}

fn vec_model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

/// Connect window callbacks to the action channel.
pub fn connect_actions(window: &AppWindow, actions: mpsc::UnboundedSender<UiAction>) {
    let tx = actions.clone();
    window.on_select_guild(move |id| {
        if let Some(id) = parse_id(&id) {
            let _ = tx.send(UiAction::SelectGuild(id));
        }
    });
    let tx = actions.clone();
    window.on_select_channel(move |id| {
        if let Some(id) = parse_id(&id) {
            let _ = tx.send(UiAction::SelectChannel(id));
        }
    });
    window.on_send_message(move |text| {
        let text = text.trim();
        if !text.is_empty() {
            let _ = actions.send(UiAction::SendMessage(text.to_owned()));
        }
    });
}

fn parse_id<T>(value: &str) -> Option<Id<T>> {
    value.parse::<u64>().ok().and_then(Id::new_checked)
}

/// Up to two initials for a server icon placeholder, e.g. "Rust Lang" -> "RL".
pub fn initials(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect();
    if initials.is_empty() {
        name.chars().take(1).collect()
    } else {
        initials.to_uppercase()
    }
}

#[cfg(test)]
mod tests {
    use super::{initials, parse_id};
    use crate::discord::{Id, marker::GuildMarker};

    #[test]
    fn initials_take_first_alphanumeric_of_two_words() {
        assert_eq!(initials("Rust Lang"), "RL");
        assert_eq!(initials("quillcord"), "Q");
        assert_eq!(initials("the [cool] crew"), "TC");
        assert_eq!(initials("!!!"), "!");
    }

    #[test]
    fn parse_id_rejects_zero_and_garbage() {
        assert_eq!(parse_id::<GuildMarker>("42"), Some(Id::new(42)));
        assert_eq!(parse_id::<GuildMarker>("0"), None);
        assert_eq!(parse_id::<GuildMarker>(""), None);
    }
}

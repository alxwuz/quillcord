//! Turns a `DiscordState` into the plain rows the Slint window shows.

use chrono::{DateTime, Local, TimeZone};

use crate::discord::{
    ChannelState, DiscordState, Id, MessageState,
    marker::{ChannelMarker, GuildMarker},
};

/// Rail id of the Direct Messages entry. Guild ids are numeric, so it can't clash.
pub(super) const DM_ID: &str = "dms";

// shortcut: only the newest messages are shown, upgrade with scroll-back in phase 2.
const MAX_MESSAGES: usize = 200;

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Selection {
    /// `None` is the Direct Messages list.
    pub(super) guild: Option<Id<GuildMarker>>,
    pub(super) channel: Option<Id<ChannelMarker>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct View {
    pub(super) guilds: Vec<GuildItem>,
    pub(super) channels: Vec<ChannelItem>,
    pub(super) messages: Vec<MessageItem>,
    pub(super) selected_guild: String,
    pub(super) selected_channel: String,
    pub(super) channel_title: String,
    pub(super) user_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct GuildItem {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) initials: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChannelItem {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) header: bool,
    pub(super) openable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MessageItem {
    pub(super) author: String,
    pub(super) time: String,
    pub(super) content: String,
}

pub(super) fn build(state: &DiscordState, selection: Selection) -> View {
    let channels = sidebar_channels(state, selection.guild);
    let selected = selection
        .channel
        .and_then(|id| channels.iter().find(|channel| channel.id == id).copied());
    View {
        guilds: guild_items(state),
        channels: channels
            .iter()
            .map(|channel| ChannelItem {
                id: channel.id.get().to_string(),
                label: channel_label(channel),
                header: channel.is_category(),
                openable: is_openable(channel),
            })
            .collect(),
        messages: selected
            .map(|channel| message_items(state, channel.id))
            .unwrap_or_default(),
        selected_guild: selection
            .guild
            .map_or_else(|| DM_ID.to_owned(), |id| id.get().to_string()),
        selected_channel: selected.map(|c| c.id.get().to_string()).unwrap_or_default(),
        channel_title: selected.map(channel_label).unwrap_or_default(),
        user_name: state.current_user().unwrap_or_default().to_owned(),
    }
}

/// The first channel worth opening when a server or the DM list is selected.
pub(super) fn first_openable_channel(
    state: &DiscordState,
    guild: Option<Id<GuildMarker>>,
) -> Option<Id<ChannelMarker>> {
    sidebar_channels(state, guild)
        .into_iter()
        .find(|channel| is_openable(channel))
        .map(|channel| channel.id)
}

pub(super) fn parse_id<M>(value: &str) -> Option<Id<M>> {
    value.parse().ok().and_then(Id::new_checked)
}

/// Text-like channels: phase 1 opens nothing else.
fn is_openable(channel: &ChannelState) -> bool {
    matches!(
        channel.kind.as_str(),
        "text" | "announcement" | "dm" | "group-dm"
    )
}

fn guild_items(state: &DiscordState) -> Vec<GuildItem> {
    let mut items = vec![GuildItem {
        id: DM_ID.to_owned(),
        name: "Direct Messages".to_owned(),
        initials: "DM".to_owned(),
    }];
    // Discord's own order lives in the user's folders; guilds missing from it go last.
    let mut ordered: Vec<_> = state
        .guild_folders()
        .iter()
        .flat_map(|folder| folder.guild_ids.iter())
        .filter_map(|id| state.guild(*id))
        .collect();
    let mut rest: Vec<_> = state
        .guilds()
        .into_iter()
        .filter(|guild| !ordered.iter().any(|known| known.id == guild.id))
        .collect();
    rest.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    ordered.extend(rest);
    items.extend(ordered.into_iter().map(|guild| GuildItem {
        id: guild.id.get().to_string(),
        name: guild.name.clone(),
        initials: initials(&guild.name),
    }));
    items
}

fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(3)
        .collect();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

fn sidebar_channels(state: &DiscordState, guild: Option<Id<GuildMarker>>) -> Vec<&ChannelState> {
    match guild {
        Some(guild_id) => ordered_guild_channels(state.sidebar_channels_for_guild(Some(guild_id))),
        None => {
            let mut dms: Vec<_> = state
                .channels_for_guild(None)
                .into_iter()
                .filter(|channel| channel.is_dm_or_group_dm())
                .collect();
            dms.sort_by_key(|channel| std::cmp::Reverse(channel.last_message_id.map(Id::get)));
            dms
        }
    }
}

/// Discord's sidebar order: channels without a category first, then each
/// category followed by its text channels and then its voice channels, all by
/// position. Threads and empty categories are left out.
fn ordered_guild_channels(channels: Vec<&ChannelState>) -> Vec<&ChannelState> {
    let sort_key = |channel: &ChannelState| {
        (
            channel.is_voice() || channel.kind == "stage",
            channel.position.unwrap_or(0),
            channel.id.get(),
        )
    };
    let children_of = |parent: Option<Id<ChannelMarker>>| {
        let mut children: Vec<_> = channels
            .iter()
            .copied()
            .filter(|channel| {
                !channel.is_thread() && !channel.is_category() && channel.parent_id == parent
            })
            .collect();
        children.sort_by_key(|channel| sort_key(channel));
        children
    };
    let mut categories: Vec<_> = channels
        .iter()
        .copied()
        .filter(|channel| channel.is_category())
        .collect();
    categories.sort_by_key(|channel| (channel.position.unwrap_or(0), channel.id.get()));

    let mut ordered = children_of(None);
    for category in categories {
        let children = children_of(Some(category.id));
        if !children.is_empty() {
            ordered.push(category);
            ordered.extend(children);
        }
    }
    ordered
}

fn channel_label(channel: &ChannelState) -> String {
    if channel.is_dm_or_group_dm() {
        if !channel.name.is_empty() {
            return channel.name.clone();
        }
        let names: Vec<_> = channel
            .recipients
            .iter()
            .map(|recipient| recipient.display_name.as_str())
            .collect();
        return if names.is_empty() {
            "Direct Message".to_owned()
        } else {
            names.join(", ")
        };
    }
    match channel.kind.as_str() {
        _ if channel.is_category() => channel.name.to_uppercase(),
        "voice" => format!("voice: {}", channel.name),
        "stage" => format!("stage: {}", channel.name),
        "forum" | "media" => format!("forum: {}", channel.name),
        _ => format!("# {}", channel.name),
    }
}

fn message_items(state: &DiscordState, channel_id: Id<ChannelMarker>) -> Vec<MessageItem> {
    let messages = state.messages_for_channel(channel_id);
    let skip = messages.len().saturating_sub(MAX_MESSAGES);
    messages
        .into_iter()
        .skip(skip)
        .map(|message| MessageItem {
            author: message.author.clone(),
            time: message_time(message.id.get(), Local::now()),
            content: message_text(message),
        })
        .collect()
}

fn message_text(message: &MessageState) -> String {
    let mut lines: Vec<String> = message
        .content
        .iter()
        .filter(|content| !content.is_empty())
        .cloned()
        .collect();
    lines.extend(
        message
            .attachments
            .iter()
            .map(|attachment| format!("[attachment: {}]", attachment.filename)),
    );
    lines.extend(
        message
            .stickers
            .iter()
            .map(|sticker| format!("[sticker: {}]", sticker.name)),
    );
    if lines.is_empty() && !message.embeds.is_empty() {
        lines.push("[embed]".to_owned());
    }
    lines.join("\n")
}

/// Local send time from the message's snowflake: "14:05" today, else with the date.
fn message_time<Tz: TimeZone>(message_id: u64, now: DateTime<Tz>) -> String {
    let millis = (message_id >> 22) + DISCORD_EPOCH_MS;
    let Some(sent) = now.timezone().timestamp_millis_opt(millis as i64).single() else {
        return String::new();
    };
    if sent.date_naive() == now.date_naive() {
        sent.format("%H:%M").to_string()
    } else {
        sent.format("%Y-%m-%d %H:%M").to_string()
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::*;
    use crate::gui::bench::fixture_state;

    #[test]
    fn fixture_view_lists_servers_channels_and_messages() {
        let state = fixture_state();
        let guild = parse_id(&build(&state, Selection::default()).guilds[1].id);
        let channel = first_openable_channel(&state, guild);
        let view = build(&state, Selection { guild, channel });

        assert_eq!(view.guilds.len(), 21, "DM entry plus 20 servers");
        assert_eq!(view.guilds[0].id, DM_ID);
        assert_eq!(view.user_name, "bench");
        // Uncategorized first, then each category with text before voice.
        let labels: Vec<_> = view.channels.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            &labels[..5],
            [
                "# welcome",
                "CATEGORY 0",
                "# chat-0-0",
                "# chat-0-1",
                "# chat-0-2"
            ]
        );
        assert_eq!(labels[5], "voice: voice-0");
        assert_eq!(labels.len(), 1 + 5 * 5);
        assert!(view.channels[1].header && !view.channels[1].openable);
        assert!(!view.channels[5].openable, "voice is not openable yet");
        assert_eq!(view.channel_title, "# welcome");
        assert_eq!(view.messages.len(), 100);
        assert_eq!(view.messages[0].content, "Fixture message 0");
        assert_eq!(view.messages[99].content, "Fixture message 99");

        let dms = build(
            &state,
            Selection {
                guild: None,
                channel: first_openable_channel(&state, None),
            },
        );
        assert_eq!(dms.selected_guild, DM_ID);
        assert_eq!(dms.channel_title, "Friend");
    }

    #[test]
    fn message_time_shows_date_only_for_older_days() {
        // Snowflake for 2026-12-10T12:00:00Z.
        let millis = Utc
            .with_ymd_and_hms(2026, 12, 10, 12, 0, 0)
            .unwrap()
            .timestamp_millis() as u64;
        let id = (millis - DISCORD_EPOCH_MS) << 22;
        let same_day = Utc.with_ymd_and_hms(2026, 12, 10, 18, 0, 0).unwrap();
        let next_day = Utc.with_ymd_and_hms(2026, 12, 11, 9, 0, 0).unwrap();
        assert_eq!(message_time(id, same_day), "12:00");
        assert_eq!(message_time(id, next_day), "2026-12-10 12:00");
    }

    #[test]
    fn initials_and_ids() {
        assert_eq!(initials("Rust Programming Language Community"), "RPL");
        assert_eq!(initials("   "), "?");
        assert_eq!(parse_id::<GuildMarker>("42").map(Id::get), Some(42));
        assert_eq!(parse_id::<GuildMarker>(DM_ID), None);
        assert_eq!(parse_id::<GuildMarker>("0"), None);
    }
}

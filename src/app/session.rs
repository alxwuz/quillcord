//! One logged-in session: turns Discord state snapshots into the main view and
//! turns window actions into backend commands.

use std::collections::HashSet;

use chrono::{DateTime, Local, TimeZone};
use tokio::sync::{mpsc, watch};

use crate::{
    DiscordClient,
    discord::{
        AppCommand, AppEvent, ChannelState, DiscordState, Id, MessageState, SequencedAppEvent,
        SnapshotRevision,
        marker::{ChannelMarker, GuildMarker, MessageMarker},
        next_message_nonce,
    },
    logging,
    ui::{ChannelItem, GuildItem, MainView, MessageItem, UiAction, UiHandle, initials},
};

/// Messages from the same author closer together than this share one header.
const GROUP_WINDOW_MILLIS: u64 = 7 * 60 * 1000;
/// Discord snowflakes count milliseconds from 2015-01-01T00:00:00Z.
const DISCORD_EPOCH_MILLIS: u64 = 1_420_070_400_000;

pub(super) enum SessionExit {
    Quit,
    SignedOut,
}

struct PendingMessage {
    channel_id: Id<ChannelMarker>,
    nonce: Id<MessageMarker>,
    content: String,
    failed: bool,
}

pub(super) struct Session {
    client: DiscordClient,
    commands: mpsc::Sender<AppCommand>,
    ui: UiHandle,
    selected_guild: Option<Id<GuildMarker>>,
    selected_channel: Option<Id<ChannelMarker>>,
    /// Channels we already sent a member-list/typing subscription for.
    subscribed_channels: HashSet<Id<ChannelMarker>>,
    pending: Vec<PendingMessage>,
    /// Latest gateway trouble, cleared when the connection resumes.
    connection_problem: Option<String>,
    view: MainView,
}

impl Session {
    pub(super) fn new(
        client: DiscordClient,
        commands: mpsc::Sender<AppCommand>,
        ui: UiHandle,
    ) -> Self {
        Self {
            client,
            commands,
            ui,
            selected_guild: None,
            selected_channel: None,
            subscribed_channels: HashSet::new(),
            pending: Vec::new(),
            connection_problem: None,
            view: MainView::default(),
        }
    }

    pub(super) async fn run(
        mut self,
        mut effects: mpsc::Receiver<SequencedAppEvent>,
        mut snapshots: watch::Receiver<SnapshotRevision>,
        actions: &mut mpsc::UnboundedReceiver<UiAction>,
    ) -> SessionExit {
        let mut effects_open = true;
        self.refresh().await;
        loop {
            tokio::select! {
                changed = snapshots.changed() => {
                    if changed.is_err() {
                        // The client is gone; nothing more will arrive.
                        return SessionExit::Quit;
                    }
                    drop(snapshots.borrow_and_update());
                    self.refresh().await;
                }
                effect = effects.recv(), if effects_open => match effect {
                    Some(effect) => {
                        if self.handle_effect(effect.event) {
                            return SessionExit::SignedOut;
                        }
                        self.refresh().await;
                    }
                    None => effects_open = false,
                },
                action = actions.recv() => match action {
                    None | Some(UiAction::Quit) => return SessionExit::Quit,
                    Some(action) => {
                        self.handle_action(action).await;
                        self.refresh().await;
                    }
                },
            }
        }
    }

    /// Returns true when the session has ended because Discord signed us out.
    fn handle_effect(&mut self, event: AppEvent) -> bool {
        match event {
            // READY lands in state, not here; `build_view` reads it from there.
            AppEvent::GatewayResumed | AppEvent::GatewayReidentified => {
                self.connection_problem = None;
            }
            AppEvent::GatewayClosed => {
                self.connection_problem = Some("Reconnecting…".to_owned());
            }
            AppEvent::GatewayError { message } => {
                logging::error("gateway", &message);
                self.connection_problem = Some(format!("Connection problem: {message}"));
            }
            AppEvent::MessageSendFailed { nonce, .. } => {
                if let Some(pending) = self.pending.iter_mut().find(|p| p.nonce == nonce) {
                    pending.failed = true;
                }
            }
            AppEvent::MessageHistoryLoadFailed {
                channel_id,
                message,
                ..
            } => {
                logging::error("history", format!("channel {channel_id}: {message}"));
            }
            AppEvent::CaptchaRequired { action } => {
                self.connection_problem = Some(format!("Discord wants a CAPTCHA to {action}"));
            }
            AppEvent::SignedOut => return true,
            _ => {}
        }
        false
    }

    async fn handle_action(&mut self, action: UiAction) {
        match action {
            UiAction::SelectGuild(guild_id) => {
                if self.selected_guild != Some(guild_id) {
                    self.selected_guild = Some(guild_id);
                    self.selected_channel = None;
                    self.send(AppCommand::SetSelectedGuild {
                        guild_id: Some(guild_id),
                    })
                    .await;
                    self.send(AppCommand::SetSelectedMessageChannel { channel_id: None })
                        .await;
                }
            }
            UiAction::SelectChannel(channel_id) => {
                if self.selected_channel != Some(channel_id) {
                    self.selected_channel = Some(channel_id);
                    self.send(AppCommand::SetSelectedMessageChannel {
                        channel_id: Some(channel_id),
                    })
                    .await;
                    if let Some(guild_id) = self.selected_guild
                        && self.subscribed_channels.insert(channel_id)
                    {
                        self.send(AppCommand::SubscribeGuildChannel {
                            guild_id,
                            channel_id,
                        })
                        .await;
                    }
                }
            }
            UiAction::SendMessage(content) => {
                let Some(channel_id) = self.selected_channel else {
                    return;
                };
                let nonce = next_message_nonce();
                self.pending.push(PendingMessage {
                    channel_id,
                    nonce,
                    content: content.clone(),
                    failed: false,
                });
                self.send(AppCommand::SendMessage {
                    channel_id,
                    nonce,
                    content,
                    reply_to: None,
                    attachments: Vec::new(),
                })
                .await;
            }
            UiAction::Quit => {}
        }
    }

    async fn send(&self, command: AppCommand) {
        if self.commands.send(command).await.is_err() {
            logging::error("app", "command loop stopped; dropping command");
        }
    }

    async fn refresh(&mut self) {
        let state = self.client.current_discord_snapshot().to_state();

        // Default to the first server once READY has arrived.
        let guild_order = ordered_guild_ids(&state);
        if self
            .selected_guild
            .is_none_or(|id| state.guild(id).is_none())
            && let Some(first) = guild_order.first().copied()
        {
            self.selected_guild = Some(first);
            self.selected_channel = None;
            self.send(AppCommand::SetSelectedGuild {
                guild_id: Some(first),
            })
            .await;
        }

        // Ask for history whenever the open channel needs it.
        if let Some(channel_id) = self
            .client
            .next_message_history_request(self.selected_channel, false)
            && self
                .commands
                .send(AppCommand::LoadMessageHistory {
                    channel_id,
                    before: None,
                })
                .await
                .is_err()
        {
            self.client.mark_message_history_request_failed(channel_id);
        }

        // Drop local echoes once Discord has confirmed them.
        if !self.pending.is_empty() {
            let confirmed: HashSet<Id<MessageMarker>> = self
                .pending
                .iter()
                .map(|p| p.channel_id)
                .collect::<HashSet<_>>()
                .into_iter()
                .flat_map(|channel_id| state.messages_for_channel(channel_id))
                .filter_map(|message| message.nonce)
                .collect();
            self.pending.retain(|p| !confirmed.contains(&p.nonce));
        }

        let next = self.build_view(&state, &guild_order);
        self.ui.apply_main_view(&self.view, &next);
        self.view = next;
    }

    fn build_view(&self, state: &DiscordState, guild_order: &[Id<GuildMarker>]) -> MainView {
        let guilds = guild_order
            .iter()
            .filter_map(|id| state.guild(*id))
            .map(|guild| GuildItem {
                id: guild.id.to_string().into(),
                name: guild.name.clone().into(),
                initials: initials(&guild.name).into(),
            })
            .collect();

        let guild_title = self
            .selected_guild
            .and_then(|id| state.guild(id))
            .map(|guild| guild.name.clone())
            .unwrap_or_default();

        let channels = match self.selected_guild {
            Some(guild_id) => channel_items(state.sidebar_channels_for_guild(Some(guild_id))),
            None => Vec::new(),
        };

        let open_channel = self.selected_channel.and_then(|id| state.channel(id));
        let channel_title = open_channel.map(|c| c.name.clone()).unwrap_or_default();
        let can_send = open_channel.is_some_and(is_text_channel);

        let messages = match self.selected_channel {
            Some(channel_id) => self.message_items(state, channel_id),
            None => Vec::new(),
        };
        let chat_empty_text = match open_channel {
            None => "Pick a channel to start reading.",
            Some(_) => "No messages here yet.",
        }
        .to_owned();

        MainView {
            user_name: state.current_user().unwrap_or("Connecting…").to_owned(),
            connection_status: match (&self.connection_problem, state.current_user()) {
                (Some(problem), _) => problem.clone(),
                (None, Some(_)) => "Online".to_owned(),
                (None, None) => "Connecting…".to_owned(),
            },
            guilds,
            selected_guild_id: id_string(self.selected_guild),
            guild_title,
            channels,
            selected_channel_id: id_string(self.selected_channel),
            channel_title,
            can_send,
            chat_empty_text,
            messages,
        }
    }

    fn message_items(
        &self,
        state: &DiscordState,
        channel_id: Id<ChannelMarker>,
    ) -> Vec<MessageItem> {
        let now = Local::now();
        let mut items = Vec::new();
        let mut previous: Option<(Id<crate::discord::marker::UserMarker>, u64)> = None;
        for message in state.messages_for_channel(channel_id) {
            let millis = snowflake_millis(message.id.get());
            let grouped = previous.is_some_and(|(author, at)| {
                author == message.author_id && millis.saturating_sub(at) < GROUP_WINDOW_MILLIS
            });
            previous = Some((message.author_id, millis));
            items.push(MessageItem {
                id: message.id.to_string().into(),
                author: message.author.clone().into(),
                time: format_time(millis, now).into(),
                content: message_text(message).into(),
                pending: false,
                grouped,
            });
        }
        let author = state.current_user().unwrap_or("You").to_owned();
        for pending in self.pending.iter().filter(|p| p.channel_id == channel_id) {
            let content = if pending.failed {
                format!("{} (not sent)", pending.content)
            } else {
                pending.content.clone()
            };
            items.push(MessageItem {
                id: format!("pending-{}", pending.nonce).into(),
                author: author.clone().into(),
                time: format_time(snowflake_millis(pending.nonce.get()), now).into(),
                content: content.into(),
                pending: true,
                grouped: false,
            });
        }
        items
    }
}

/// Servers in the user's sidebar order (folders flattened), then any server
/// the folder settings do not mention.
fn ordered_guild_ids(state: &DiscordState) -> Vec<Id<GuildMarker>> {
    let mut seen = HashSet::new();
    let mut ordered: Vec<Id<GuildMarker>> = state
        .guild_folders()
        .iter()
        .flat_map(|folder| folder.guild_ids.iter().copied())
        .filter(|id| state.guild(*id).is_some() && seen.insert(*id))
        .collect();
    let mut rest: Vec<_> = state
        .guilds()
        .into_iter()
        .filter(|guild| !seen.contains(&guild.id))
        .map(|guild| (guild.name.to_lowercase(), guild.id))
        .collect();
    rest.sort();
    ordered.extend(rest.into_iter().map(|(_, id)| id));
    ordered
}

fn is_text_channel(channel: &ChannelState) -> bool {
    matches!(channel.kind.as_str(), "text" | "announcement")
}

/// Uncategorised channels first, then each category followed by its children;
/// within a group text channels come before voice ones, each by position.
fn channel_items(channels: Vec<&ChannelState>) -> Vec<ChannelItem> {
    let channels: Vec<&ChannelState> = channels.into_iter().filter(|c| !c.is_thread()).collect();
    let sort_key = |c: &ChannelState| {
        (
            c.is_voice() || c.kind == "stage",
            c.position.unwrap_or(0),
            c.id,
        )
    };

    let mut categories: Vec<&ChannelState> = channels
        .iter()
        .copied()
        .filter(|c| c.is_category())
        .collect();
    categories.sort_by_key(|c| (c.position.unwrap_or(0), c.id));
    let category_ids: HashSet<_> = categories.iter().map(|c| c.id).collect();

    let item = |c: &ChannelState| ChannelItem {
        id: c.id.to_string().into(),
        name: c.name.clone().into(),
        is_category: false,
        can_open: is_text_channel(c),
    };

    let mut loose: Vec<&ChannelState> = channels
        .iter()
        .copied()
        .filter(|c| !c.is_category() && c.parent_id.is_none_or(|p| !category_ids.contains(&p)))
        .collect();
    loose.sort_by_key(|c| sort_key(c));

    let mut items: Vec<ChannelItem> = loose.into_iter().map(item).collect();
    for category in categories {
        let mut children: Vec<&ChannelState> = channels
            .iter()
            .copied()
            .filter(|c| c.parent_id == Some(category.id) && !c.is_category())
            .collect();
        if children.is_empty() {
            continue;
        }
        children.sort_by_key(|c| sort_key(c));
        items.push(ChannelItem {
            id: category.id.to_string().into(),
            name: category.name.to_uppercase().into(),
            is_category: true,
            can_open: false,
        });
        items.extend(children.into_iter().map(item));
    }
    items
}

fn message_text(message: &MessageState) -> String {
    let mut text = message.content.clone().unwrap_or_default();
    // Media rendering arrives in phase 3; until then name what is attached.
    for attachment in &message.attachments {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[attachment: {}]", attachment.filename));
    }
    if !message.stickers.is_empty() && text.is_empty() {
        text = "[sticker]".to_owned();
    }
    if text.is_empty() && !message.embeds.is_empty() {
        text = "[embed]".to_owned();
    }
    text
}

fn snowflake_millis(id: u64) -> u64 {
    (id >> 22) + DISCORD_EPOCH_MILLIS
}

fn format_time(millis: u64, now: DateTime<Local>) -> String {
    let Some(time) = Local.timestamp_millis_opt(millis as i64).single() else {
        return String::new();
    };
    if time.date_naive() == now.date_naive() {
        format!("Today at {}", time.format("%H:%M"))
    } else {
        time.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn id_string<T>(id: Option<Id<T>>) -> String {
    id.map(|id| id.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{DISCORD_EPOCH_MILLIS, snowflake_millis};

    #[test]
    fn snowflake_millis_reads_the_timestamp_bits() {
        assert_eq!(snowflake_millis(0), DISCORD_EPOCH_MILLIS);
        // Discord's documented example snowflake: 2016-04-30T11:18:25.796Z.
        assert_eq!(snowflake_millis(175_928_847_299_117_063), 1_462_015_105_796);
    }
}

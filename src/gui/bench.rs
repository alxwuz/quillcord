//! `quillcord --bench-idle <seconds>`: shows the main window filled from a
//! synthetic READY payload, with no network, then quits. CI measures its memory
//! and CPU while it sits idle.

use std::time::Duration;

use serde_json::{Value, json};
use slint::ComponentHandle;

use super::view::{self, Selection};
use crate::{Result, discord::DiscordState};

const SERVERS: u64 = 20;
const CATEGORIES: u64 = 5;
const TEXT_PER_CATEGORY: u64 = 3;
const MESSAGES: u64 = 100;

pub fn run(seconds: u64) -> Result<()> {
    // The real app idles with a Tokio runtime alongside the UI, so the bench does too.
    let _runtime = tokio::runtime::Runtime::new()?;
    let window = super::create_window()?;
    let state = fixture_state();
    let guild = view::parse_id(&view::build(&state, Selection::default()).guilds[1].id);
    let channel = view::first_openable_channel(&state, guild);
    super::apply_view(
        &window,
        view::build(&state, Selection { guild, channel }),
        true,
    );
    window.set_logged_in(true);

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::SingleShot,
        Duration::from_secs(seconds),
        || {
            let _ = slint::quit_event_loop();
        },
    );
    window.run().map_err(super::ui_error)
}

/// The bench's Discord state: 20 servers of 21 channels, one DM, and 100
/// messages in the first server's first channel.
pub(crate) fn fixture_state() -> DiscordState {
    let mut state = DiscordState::default();
    for frame in fixture_frames() {
        for event in crate::discord::parse_user_account_event(&frame.to_string()) {
            state.apply_event(&event);
        }
    }
    state
}

fn fixture_frames() -> Vec<Value> {
    let guilds: Vec<Value> = (1..=SERVERS).map(guild).collect();
    let ready = json!({
        "t": "READY",
        "d": {
            "user": { "id": "1", "username": "bench" },
            "guilds": guilds,
            "private_channels": [{
                "id": "50",
                "type": 1,
                "recipients": [{ "id": "2", "username": "friend", "global_name": "Friend" }]
            }]
        }
    });
    // Fixed time so message ids, and so timestamps, are the same every run.
    let base = (1_764_547_200_000u64 - 1_420_070_400_000) << 22;
    let messages = (0..MESSAGES).map(|i| {
        json!({
            "t": "MESSAGE_CREATE",
            "d": {
                "id": (base + i).to_string(),
                "channel_id": channel_id(1, 0).to_string(),
                "guild_id": guild_id(1).to_string(),
                "author": { "id": "2", "username": "friend", "global_name": "Friend" },
                "content": format!("Fixture message {i}"),
                "timestamp": "2025-12-01T00:00:00.000000+00:00",
                "type": 0
            }
        })
    });
    std::iter::once(ready).chain(messages).collect()
}

fn guild_id(guild: u64) -> u64 {
    guild * 1_000
}

/// Channel `index` of `guild`: 0 is the uncategorized "welcome" channel.
fn channel_id(guild: u64, index: u64) -> u64 {
    guild_id(guild) + 1 + index
}

fn guild(guild: u64) -> Value {
    let mut channels = vec![json!({
        "id": channel_id(guild, 0).to_string(), "type": 0, "name": "welcome", "position": 0
    })];
    let mut next = 1;
    for category in 0..CATEGORIES {
        let category_id = channel_id(guild, next);
        next += 1;
        channels.push(json!({
            "id": category_id.to_string(), "type": 4,
            "name": format!("Category {category}"), "position": category
        }));
        for text in 0..TEXT_PER_CATEGORY {
            channels.push(json!({
                "id": channel_id(guild, next).to_string(), "type": 0,
                "name": format!("chat-{category}-{text}"), "position": text,
                "parent_id": category_id.to_string()
            }));
            next += 1;
        }
        channels.push(json!({
            "id": channel_id(guild, next).to_string(), "type": 2,
            "name": format!("voice-{category}"), "position": 0,
            "parent_id": category_id.to_string()
        }));
        next += 1;
    }
    json!({
        "id": guild_id(guild).to_string(),
        "name": format!("Bench Server {guild}"),
        "owner_id": "1",
        "channels": channels
    })
}

//! A notice in the form Discord takes. It refuses the JSON every other webhook gets with status 400,
//! as it wants `content` or `embeds`.

use serde_json::{json, Value};

use super::look::Notice;
use crate::outgoing::Address;

/// What fits into one message is counted in characters, `MAX_TEXT` with what is escaped. A report
/// is cut before, line by line.
pub(super) const MAX_REPORT_BYTES: usize = 3000;
const MAX_TITLE: usize = 256;
const MAX_TEXT: usize = 4096;

const HOSTS: [&str; 4] = [
    "discord.com",
    "discordapp.com",
    "ptb.discord.com",
    "canary.discord.com",
];

/// Coral, green and navy of the interface.
const WRONG: u32 = 0x00f4_7067;
const WELL: u32 = 0x006d_ba73;
const NEWS: u32 = 0x004a_5568;

/// Whether the address is a webhook of Discord. One that ends with `/slack` or `/github` takes the
/// form of those.
pub(super) fn is_meant(url: &str) -> bool {
    let Some(address) = Address::parse(url) else {
        return false;
    };
    let path = address.path.split('?').next().unwrap_or_default();
    let path = path.trim_end_matches('/');
    HOSTS
        .iter()
        .any(|host| address.host.eq_ignore_ascii_case(host))
        && path.starts_with("/api/")
        && path.contains("/webhooks/")
        && !path.ends_with("/slack")
        && !path.ends_with("/github")
}

pub(super) fn message(notice: &Notice, title: &str, text: &str) -> Value {
    let color = if notice.report.is_some() {
        NEWS
    } else if notice.over || notice.trial {
        WELL
    } else {
        WRONG
    };
    json!({
        "embeds": [{
            "title": cut(&escaped(title), MAX_TITLE),
            "description": cut(&escaped(text), MAX_TEXT),
            "color": color,
        }],
        // Whatever a name says, nobody is called.
        "allowed_mentions": { "parse": [] },
    })
}

/// A name is shown as it is: no Markdown, no link, no mention.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '#' | '[' | ']' | '(' | ')' => {
                escaped.extend(['\\', c]);
            }
            // Without this an address becomes a link and `@name` looks like a call.
            ':' | '@' => escaped.extend([c, '\u{200b}']),
            c => escaped.push(c),
        }
    }
    escaped
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 3).collect();
    // Half an escape would swallow the first dot.
    format!("{}...", kept.trim_end_matches('\\'))
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::watch::NoticeEvent;

    use super::*;

    fn notice() -> Notice {
        Notice {
            event: NoticeEvent::BackupFailed,
            over: false,
            device: None,
            job: None,
            member: None,
            at_ms: 0,
            days: None,
            trial: false,
            milder: false,
            paused: false,
            report: None,
        }
    }

    #[test]
    fn knows_a_webhook_of_discord_by_its_address() {
        for url in [
            "https://discord.com/api/webhooks/1/token",
            "https://discord.com/api/v10/webhooks/1/token?thread_id=2",
            "https://discordapp.com/api/webhooks/1/token",
            "https://Canary.Discord.com/api/webhooks/1/token/",
        ] {
            assert!(is_meant(url), "{url}");
        }
        for url in [
            "https://discord.com/api/webhooks/1/token/slack",
            "https://discord.com/api/webhooks/1/token/github?wait=true",
            "https://discord.com.example.org/api/webhooks/1/token",
            "https://example.org/discord.com/api/webhooks/1/token",
            "https://hooks.example.org/hook",
            "discord.com",
        ] {
            assert!(!is_meant(url), "{url}");
        }
    }

    #[test]
    fn holds_what_discord_asks_for() {
        let body = message(
            &notice(),
            "Backup failed: Photos",
            "Backup failed\nJob: Photos",
        );
        let embed = &body["embeds"][0];
        assert_eq!(embed["title"], "Backup failed:\u{200b} Photos");
        assert_eq!(embed["description"], "Backup failed\nJob:\u{200b} Photos");
        assert_eq!(embed["color"], WRONG);
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        let over = Notice {
            over: true,
            ..notice()
        };
        assert_eq!(message(&over, "", "")["embeds"][0]["color"], WELL);
    }

    #[test]
    fn a_name_calls_and_links_nothing() {
        let name = "@everyone <@1> [a](https://example.org) **b** https://example.org";
        let body = message(&notice(), name, name);
        for part in ["title", "description"] {
            let said = body["embeds"][0][part].as_str().unwrap();
            for call in ["@everyone", " <", "](", "://", " **"] {
                assert!(!said.contains(call), "{call} in {said}");
            }
        }
    }

    #[test]
    fn stays_within_the_limits_of_a_message() {
        let long = "ä*".repeat(5000);
        let body = message(&notice(), &long, &long);
        for (part, max) in [("title", MAX_TITLE), ("description", MAX_TEXT)] {
            let said = body["embeds"][0][part].as_str().unwrap();
            assert!(said.chars().count() <= max);
            assert!(said.ends_with("..."));
            assert!(!said.ends_with("\\..."), "{part}");
        }
    }
}

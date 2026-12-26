//! Sending the outbox.

use std::collections::HashMap;
use std::time::Duration;

use hangar_backup_protocol::watch::{NoticeChannel, NoticeEvent, NoticeSettings, WebhookNotice};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper::Request;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use tokio::task::{JoinError, JoinSet};
use zeroize::Zeroizing;

use super::look::Notice;
use super::mail::{MailError, Mailbox};
use super::texts::Texts;
use super::{discord, mail, NoticeError, Notices, DAY_MS};
use crate::names::{from_json, parse};
use crate::outgoing::{Address, Outgoing, OutgoingError};

/// For one request to ntfy or a webhook.
const WEB_LIMIT: Duration = Duration::from_secs(30);
const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// Above 4096 bytes ntfy makes a file of a message, which many servers do not take.
const MAX_NTFY_BYTES: usize = 3900;
/// A notice a channel does not take is tried again after a minute, then after twice as long each
/// time, and given up when it is this old.
const RETRY_MS: i64 = 60 * 1000;
const MAX_RETRY_MS: i64 = 6 * 60 * 60 * 1000;
const GIVE_UP_MS: i64 = 3 * DAY_MS;
/// Channels that are sent to at the same time.
const AT_ONCE: usize = 8;

#[derive(Debug, thiserror::Error)]
pub(super) enum SendError {
    #[error(transparent)]
    Outgoing(#[from] OutgoingError),
    #[error(transparent)]
    Mail(#[from] MailError),
    #[error("the settings of this channel are not valid")]
    Channel,
}

impl SendError {
    /// Without what the other side said: a mail server may repeat an address in its answer.
    fn for_log(&self) -> String {
        match self {
            Self::Mail(error) => error.for_log(),
            error => error.to_string(),
        }
    }
}

#[derive(sqlx::FromRow)]
struct Waiting {
    id: i64,
    channel: Vec<u8>,
    event: String,
    over: bool,
    device_name: Option<String>,
    job_name: Option<String>,
    member_name: Option<String>,
    created_ms: i64,
    days: Option<i64>,
    tries: i64,
    next_ms: i64,
    untried: bool,
    paused: bool,
    report: Option<String>,
    /// The channel, when it is none of the settings any more.
    former: Option<Vec<u8>>,
}

impl Notices {
    /// Sends what is due, each channel in the order things happened.
    pub async fn deliver(&self, out: &Outgoing, now_ms: i64) -> Result<(), NoticeError> {
        let waiting: Vec<Waiting> = sqlx::query_as("SELECT * FROM notice_outbox ORDER BY id")
            .fetch_all(&self.pool)
            .await?;
        if waiting.is_empty() {
            return Ok(());
        }
        let settings = self.stored().await?;
        let mut queues: HashMap<_, Vec<Waiting>> = HashMap::new();
        for row in waiting {
            let to = (row.channel.clone(), row.former.clone());
            queues.entry(to).or_default().push(row);
        }
        // Those of the settings first: many of before that do not answer must not hold them up.
        let mut queues: Vec<_> = queues.into_iter().collect();
        queues.sort_by_key(|((_, former), _)| former.is_some());
        let mut sending = JoinSet::new();
        for ((id, former), queue) in queues {
            let mut settings = settings.clone();
            let channel = match &former {
                Some(former) => self.opened_former(former).map(|(channel, language)| {
                    settings.language = language;
                    channel
                }),
                None => settings
                    .channels
                    .iter()
                    .find(|channel| self.channel_id(channel) == id)
                    .cloned(),
            };
            let Some(channel) = channel else {
                sqlx::query("DELETE FROM notice_outbox WHERE channel = ? AND former IS ?")
                    .bind(id)
                    .bind(former)
                    .execute(&self.pool)
                    .await?;
                continue;
            };
            if sending.len() >= AT_ONCE {
                sent(sending.join_next().await)?;
            }
            let (out, pool) = (out.clone(), self.pool.clone());
            sending.spawn(async move {
                deliver_queue(&out, &pool, &channel, &settings, queue, now_ms).await
            });
        }
        while !sending.is_empty() {
            sent(sending.join_next().await)?;
        }
        Ok(())
    }
}

/// What came of one of the queues.
fn sent(done: Option<Result<Result<(), sqlx::Error>, JoinError>>) -> Result<(), sqlx::Error> {
    match done {
        Some(Ok(result)) => result,
        Some(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Some(Err(_)) | None => Ok(()),
    }
}

/// Told each time it begins.
pub(super) fn is_urgent(event: NoticeEvent) -> bool {
    matches!(
        event,
        NoticeEvent::MassChange
            | NoticeEvent::StoreDamaged
            | NoticeEvent::LockLowering
            | NoticeEvent::LockRaised
            | NoticeEvent::ClockJumped
            | NoticeEvent::RescueCode
            | NoticeEvent::RescueUsed
            | NoticeEvent::PasswordKnown
            | NoticeEvent::MemberAdded
            | NoticeEvent::BackupsDeleted
            | NoticeEvent::CopyWeakened
            | NoticeEvent::BackupsWeakened
            | NoticeEvent::MemberAccess
            | NoticeEvent::DeviceAdded
            | NoticeEvent::TrialsOff
            | NoticeEvent::PasskeyAdded
            | NoticeEvent::ShareCreated
    )
}

async fn deliver_queue(
    out: &Outgoing,
    pool: &SqlitePool,
    channel: &NoticeChannel,
    settings: &NoticeSettings,
    queue: Vec<Waiting>,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    for row in queue {
        // The later ones wait behind it, or the end of a trouble would come before its beginning.
        if row.next_ms > now_ms {
            break;
        }
        let notice = Notice {
            event: parse(&row.event)?,
            over: row.over,
            device: row.device_name,
            job: row.job_name,
            member: row.member_name,
            at_ms: row.created_ms,
            days: row.days,
            trial: false,
            milder: row.untried,
            paused: row.paused,
            report: row.report.as_deref().map(from_json).transpose()?,
        };
        let sent = send(out, channel, settings, &notice, now_ms).await;
        let kind = match channel {
            NoticeChannel::Mail { .. } => "mail",
            NoticeChannel::Ntfy { .. } => "ntfy",
            NoticeChannel::Webhook { .. } => "webhook",
        };
        let given_up = now_ms - row.created_ms > GIVE_UP_MS;
        match &sent {
            Ok(refused) => {
                for error in refused {
                    eprintln!(
                        "error: a notice by {kind} went out, but {}",
                        error.for_log()
                    );
                }
            }
            Err(error) if given_up => {
                eprintln!("error: a notice by {kind} is given up: {}", error.for_log())
            }
            Err(error) if row.tries == 0 => {
                eprintln!(
                    "error: a notice by {kind} was not sent and is tried again: {}",
                    error.for_log()
                );
            }
            Err(_) => {}
        }
        if sent.is_ok() || given_up {
            sqlx::query("DELETE FROM notice_outbox WHERE id = ?")
                .bind(row.id)
                .execute(pool)
                .await?;
            continue;
        }
        let wait = RETRY_MS << row.tries.clamp(0, 10);
        sqlx::query("UPDATE notice_outbox SET tries = tries + 1, next_ms = ? WHERE id = ?")
            .bind(now_ms + wait.min(MAX_RETRY_MS))
            .bind(row.id)
            .execute(pool)
            .await?;
        break;
    }
    Ok(())
}

/// Title and text.
pub(super) fn written(
    settings: &NoticeSettings,
    notice: &Notice,
    max_report_bytes: usize,
) -> Option<(String, String)> {
    let texts = Texts::of(&settings.language)?;
    if let Some(figures) = &notice.report {
        let title = texts.report.title.to_owned();
        return Some((title, figures.written(texts, max_report_bytes)));
    }
    if notice.trial {
        return Some((texts.trial.to_owned(), texts.trial_text.to_owned()));
    }
    let words = texts.words(notice.event, notice.milder);
    let what = if notice.over { words.over } else { words.wrong };
    let days = notice.days.unwrap_or(settings.overdue_days.into());
    let what = what.replace("{days}", &days.to_string());
    let title = match (&notice.job, &notice.device) {
        (Some(job), Some(device)) => format!("{what}: {job} ({device})"),
        _ => what.clone(),
    };
    let mut lines = vec![what];
    let mut line = |label: &str, value: &Option<String>| {
        if let Some(value) = value {
            lines.push(format!("{label}: {value}"));
        }
    };
    line(texts.device, &notice.device);
    line(texts.job, &notice.job);
    line(texts.member, &notice.member);
    if !notice.over {
        let hint = if notice.paused {
            texts.paused
        } else {
            words.hint
        };
        lines.push(format!("\n{hint}"));
    }
    Some((title, lines.join("\n")))
}

/// Returns the recipients of a mail that were refused although it went out to others.
pub(super) async fn send(
    out: &Outgoing,
    channel: &NoticeChannel,
    settings: &NoticeSettings,
    notice: &Notice,
    now_ms: i64,
) -> Result<Vec<MailError>, SendError> {
    let room = match channel {
        NoticeChannel::Ntfy { .. } => MAX_NTFY_BYTES,
        NoticeChannel::Webhook { url } if discord::is_meant(url) => discord::MAX_REPORT_BYTES,
        _ => usize::MAX,
    };
    let (title, text) = written(settings, notice, room).ok_or(SendError::Channel)?;
    match channel {
        NoticeChannel::Mail {
            host,
            port,
            security,
            user,
            password,
            from,
            to,
        } => {
            let mailbox = Mailbox {
                host,
                port: *port,
                security: *security,
                sign_in: user
                    .as_deref()
                    .map(|user| (user, password.as_deref().unwrap_or_default())),
                from,
                to,
            };
            Ok(mail::send(out, &mailbox, &title, &text, now_ms).await?)
        }
        NoticeChannel::Ntfy { url, topic, token } => {
            let (tag, priority) = match (notice.trial, notice.over) {
                _ if notice.report.is_some() => ("bar_chart", 3),
                (false, false) => ("warning", 4),
                _ => ("white_check_mark", 3),
            };
            let body = json!({
                "topic": topic, "title": title, "message": text, "tags": [tag],
                "priority": priority,
            });
            post(out, url, token.as_deref(), &body).await?;
            Ok(Vec::new())
        }
        NoticeChannel::Webhook { url } => {
            post(out, url, None, &webhook_body(url, notice, title, &text)).await?;
            Ok(Vec::new())
        }
    }
}

/// What a webhook gets: Discord its own form, everybody else the one of `docs/http-api.md`.
fn webhook_body(url: &str, notice: &Notice, title: String, text: &str) -> Value {
    if discord::is_meant(url) {
        return discord::message(notice, &title, text);
    }
    json!(WebhookNotice {
        event: notice.event,
        title,
        text: escaped(text),
        device_name: notice.device.clone(),
        job_name: notice.job.clone(),
        member_name: notice.member.clone(),
        at: notice.at_ms / 1000,
        over: notice.over,
        trial: notice.trial,
    })
}

/// Slack reads `<...>` in a text as a link or as a call of everybody, Mattermost `@name` as a call and
/// `[...](...)` as a link. A space without width behind `@` and the brackets ends that, and the text
/// looks as before; an escape of Markdown would show in Slack.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '@' | '[' | ']' => escaped.extend([c, '\u{200b}']),
            c => escaped.push(c),
        }
    }
    escaped
}

async fn post(
    out: &Outgoing,
    url: &str,
    token: Option<&str>,
    body: &impl serde::Serialize,
) -> Result<(), SendError> {
    let address = Address::parse(url).ok_or(SendError::Channel)?;
    let body = serde_json::to_vec(body).map_err(|_| SendError::Channel)?;
    let mut request = Request::post(&address.path)
        .header(CONTENT_TYPE, "application/json")
        .header("user-agent", "hangar-backup-server");
    if let Some(token) = token {
        let value = Zeroizing::new(format!("Bearer {token}"));
        let mut value =
            hyper::header::HeaderValue::from_str(&value).map_err(|_| SendError::Channel)?;
        value.set_sensitive(true);
        request = request.header(AUTHORIZATION, value);
    }
    let request = request
        .body(Bytes::from(body))
        .map_err(|_| SendError::Channel)?;
    let mut site = out.site(address);
    let answer = site.send(request, MAX_ANSWER_BYTES, WEB_LIMIT);
    answer.await?.accepted()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::watch::NoticeEvent;

    use super::*;

    #[test]
    fn only_a_webhook_of_discord_gets_its_form() {
        let notice = Notice {
            event: NoticeEvent::BackupFailed,
            over: false,
            device: Some("Office PC".to_owned()),
            job: None,
            member: None,
            at_ms: 0,
            days: None,
            trial: false,
            milder: false,
            paused: false,
            report: None,
        };
        let body = |url| webhook_body(url, &notice, "Title".to_owned(), "Text");
        let discord = body("https://discord.com/api/webhooks/1/token");
        assert_eq!(discord["embeds"][0]["title"], "Title");
        assert_eq!(discord["event"], Value::Null);
        for url in [
            "https://discord.com/api/webhooks/1/token/slack",
            "https://hooks.example.org/hook",
        ] {
            let own = body(url);
            assert_eq!(own["text"], "Text", "{url}");
            assert_eq!(own["device_name"], "Office PC", "{url}");
            assert_eq!(own["embeds"], Value::Null, "{url}");
        }
    }
}

//! The settings of the notices: what is accepted, and what of it leaves the server.

use std::collections::HashSet;

use hangar_backup_protocol::watch::{
    NoticeChannel, NoticeEvent, NoticeSettings, MAX_CHANNELS, SECRET_KEPT,
};

use super::mail::{is_address, is_host};
use super::texts::Texts;
use super::weekly::is_plan;
use super::{NoticeError, Notices};
use crate::outgoing::Address;

const MAX_RECIPIENTS: usize = 20;
const MAX_TEXT_BYTES: usize = 2000;

impl Notices {
    /// The settings with the secrets that were sent back as they are shown put in again, and valid.
    pub(super) async fn completed(
        &self,
        mut new: NoticeSettings,
    ) -> Result<NoticeSettings, NoticeError> {
        let invalid = |what| Err(NoticeError::Settings(what));
        if new.channels.len() > MAX_CHANNELS {
            return invalid("too many channels");
        }
        if !(1..=90).contains(&new.overdue_days) {
            return invalid("the days");
        }
        if Texts::of(&new.language).is_none() {
            return invalid("the language");
        }
        if new.events.contains(&NoticeEvent::Weekly) {
            return invalid("the weekly report is no event, it has a setting of its own");
        }
        if new.events.contains(&NoticeEvent::NoticesChanged) {
            return invalid("the last word to a channel is always sent");
        }
        if !new.weekly.as_ref().is_none_or(is_plan) {
            return invalid("the time of the weekly report");
        }
        let mut seen = HashSet::new();
        new.events.retain(|event| seen.insert(*event));
        let mut stored = self.stored().await?.channels;
        for channel in &mut new.channels {
            keep_secret(channel, &mut stored)?;
            check(channel)?;
        }
        Ok(new)
    }
}

pub(super) fn shown(channel: &NoticeChannel) -> NoticeChannel {
    let mut channel = channel.clone();
    let hide = |secret: &mut Option<String>| {
        if let Some(secret) = secret {
            SECRET_KEPT.clone_into(secret);
        }
    };
    match &mut channel {
        NoticeChannel::Mail { password, .. } => hide(password),
        NoticeChannel::Ntfy { token, .. } => hide(token),
        NoticeChannel::Webhook { url } => *url = shortened(url),
    }
    channel
}

/// The server a webhook leads to, and enough of the end to tell two apart.
pub(super) fn shortened(url: &str) -> String {
    const END: usize = 4;
    let Some(address) = Address::parse(url) else {
        return "...".to_owned();
    };
    let scheme = if address.tls { "https" } else { "http" };
    let end = match address.path.len() {
        0..=1 => return url.to_owned(),
        // Most of a short one would be shown.
        2..=16 => "",
        length => &address.path[length - END..],
    };
    format!("{scheme}://{}/...{end}", address.authority)
}

/// Puts back the secret of a channel that came as it is shown. A secret only goes back to the
/// place it was given for: somebody at an open browser could otherwise have it sent elsewhere.
fn keep_secret(
    channel: &mut NoticeChannel,
    stored: &mut Vec<NoticeChannel>,
) -> Result<(), NoticeError> {
    let is_kept = |secret: &Option<String>| secret.as_deref() == Some(SECRET_KEPT);
    let missing = NoticeError::Settings("a secret has to be entered again");
    match channel {
        NoticeChannel::Mail {
            host,
            port,
            user,
            password,
            ..
        } if is_kept(password) => {
            let own = stored.iter().find_map(|stored| match stored {
                NoticeChannel::Mail {
                    host: at,
                    port: on,
                    user: of,
                    password: Some(password),
                    ..
                } if at == host && on == port && of == user => Some(password.clone()),
                _ => None,
            });
            *password = Some(own.ok_or(missing)?);
        }
        NoticeChannel::Ntfy { url, token, .. } if is_kept(token) => {
            let own = stored.iter().find_map(|stored| match stored {
                NoticeChannel::Ntfy {
                    url: at,
                    token: Some(token),
                    ..
                } if at == url => Some(token.clone()),
                _ => None,
            });
            *token = Some(own.ok_or(missing)?);
        }
        NoticeChannel::Webhook { url } => {
            let own = stored.iter().position(|stored| match stored {
                NoticeChannel::Webhook { url: whole } => shortened(whole) == *url,
                _ => false,
            });
            if let Some(index) = own {
                // Taken out: two that look the same both stay.
                *channel = stored.remove(index);
            } else if url.contains("/...") {
                return Err(missing);
            }
        }
        _ => {}
    }
    Ok(())
}

fn check(channel: &NoticeChannel) -> Result<(), NoticeError> {
    let invalid = |what| Err(NoticeError::Settings(what));
    let is_text = |text: &str| {
        !text.is_empty() && text.len() <= MAX_TEXT_BYTES && !text.chars().any(char::is_control)
    };
    match channel {
        NoticeChannel::Mail {
            host,
            port,
            user,
            password,
            from,
            to,
            ..
        } => {
            if !is_host(host) || *port == 0 {
                return invalid("the mail server");
            }
            if !is_address(from) {
                return invalid("the sender");
            }
            if to.is_empty() || to.len() > MAX_RECIPIENTS || !to.iter().all(|to| is_address(to)) {
                return invalid("the recipients");
            }
            let signs_in = match (user, password) {
                (Some(user), Some(password)) => is_text(user) && is_text(password),
                (None, None) => true,
                _ => false,
            };
            if !signs_in {
                return invalid("the user and the password of the mail server");
            }
        }
        NoticeChannel::Ntfy { url, topic, token } => {
            // Access data in the query would be shown as part of the address.
            if Address::parse(url).is_none() || url.contains('?') {
                return invalid("the address of the ntfy server");
            }
            let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
            if !(1..=64).contains(&topic.len()) || !topic.bytes().all(allowed) {
                return invalid("the topic");
            }
            let token = token.as_deref();
            if token.is_some_and(|t| !is_text(t) || !t.bytes().all(|b| b.is_ascii_graphic())) {
                return invalid("the token");
            }
        }
        NoticeChannel::Webhook { url } => {
            if Address::parse(url).is_none() {
                return invalid("the address of the webhook");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhook_shows_no_secret() {
        let shown = shortened("https://hooks.example.org/services/T0/B0/verysecretword");
        assert_eq!(shown, "https://hooks.example.org/...word");
        assert_eq!(shortened("https://nas/?k=secret"), "https://nas/...");
        assert_eq!(shortened("https://nas:8443/"), "https://nas:8443/");
    }
}

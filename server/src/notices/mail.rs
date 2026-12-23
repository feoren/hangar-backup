//! A mail over SMTP (RFC 5321), always inside TLS: from the first byte or after STARTTLS, and never
//! without it. Only what a notice needs, instead of a mail library with its own TLS and parsers.

use std::time::Duration;

use base64::prelude::{Engine as _, BASE64_STANDARD};
use hangar_backup_protocol::watch::MailSecurity;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use zeroize::Zeroizing;

use crate::clock::Civil;
use crate::outgoing::{BoxStream, Outgoing, OutgoingError};
use crate::secret::{self, NoRandomness};

/// For the whole mail.
pub const LIMIT: Duration = Duration::from_secs(60);
const MAX_REPLY_BYTES: usize = 16 * 1024;
/// Of what the server says in an error.
const MAX_REASON_CHARS: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error(transparent)]
    Outgoing(#[from] OutgoingError),
    #[error("the mail server does not offer STARTTLS, and without it nothing is sent")]
    NoStartTls,
    #[error("the mail server offers no way to sign in that this server knows")]
    NoSignIn,
    #[error("the mail server refused {step}: {code} {reason}")]
    Refused {
        step: &'static str,
        code: u16,
        /// In the words of the mail server; for the admin only.
        reason: String,
    },
    #[error("the mail server refused {to}: {code} {reason}")]
    Recipient {
        to: String,
        code: u16,
        /// In the words of the mail server; for the admin only.
        reason: String,
    },
    #[error("this is no mail server")]
    NoSmtp,
    #[error(transparent)]
    Random(#[from] NoRandomness),
}

impl MailError {
    /// Without the words of the mail server and without an address.
    pub fn for_log(&self) -> String {
        match self {
            Self::Refused { step, code, .. } => format!("the mail server refused {step}: {code}"),
            Self::Recipient { code, .. } => {
                format!("the mail server refused a recipient: {code}")
            }
            error => error.to_string(),
        }
    }
}

pub struct Mailbox<'a> {
    pub host: &'a str,
    pub port: u16,
    pub security: MailSecurity,
    pub sign_in: Option<(&'a str, &'a str)>,
    pub from: &'a str,
    pub to: &'a [String],
}

/// A mail address as this server takes one: plain ASCII, nothing that could end a line, a header
/// or the brackets around it.
pub fn is_address(text: &str) -> bool {
    let Some((name, host)) = text.rsplit_once('@') else {
        return false;
    };
    let allowed = |byte: u8| byte.is_ascii_graphic() && !b"<>()[]\\,;:\"@".contains(&byte);
    text.len() <= 254 && !name.is_empty() && name.bytes().all(allowed) && is_host(host)
}

pub fn is_host(text: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-._".contains(&byte);
    !text.is_empty() && text.len() <= 253 && text.bytes().all(allowed)
}

/// Sends one mail to everybody the mail server takes. It is an error when that is nobody; those it
/// refused besides come back.
pub async fn send(
    out: &Outgoing,
    mailbox: &Mailbox<'_>,
    subject: &str,
    text: &str,
    now_ms: i64,
) -> Result<Vec<MailError>, MailError> {
    tokio::time::timeout(LIMIT, deliver(out, mailbox, subject, text, now_ms))
        .await
        .map_err(|_| OutgoingError::Timeout)?
}

async fn deliver(
    out: &Outgoing,
    mailbox: &Mailbox<'_>,
    subject: &str,
    text: &str,
    now_ms: i64,
) -> Result<Vec<MailError>, MailError> {
    let stream = out.connect(mailbox.host, mailbox.port, true).await?;
    // An address in brackets is what a client without a public name says.
    let me = match stream.local_addr().map(|own| own.ip().to_canonical()) {
        Ok(std::net::IpAddr::V6(ip)) => format!("[IPv6:{ip}]"),
        Ok(ip) => format!("[{ip}]"),
        Err(_) => "[127.0.0.1]".to_owned(),
    };
    let hello = format!("EHLO {me}");
    let mut session = match mailbox.security {
        MailSecurity::Tls => {
            let mut session = Session::new(out.encrypt(mailbox.host, stream).await?);
            session.expect("the connection", 220).await?;
            session
        }
        MailSecurity::Starttls => {
            let mut plain = Session::new(Box::new(stream));
            plain.expect("the connection", 220).await?;
            let offers = plain.ask("the greeting", &hello, 250).await?;
            if !offers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("STARTTLS"))
            {
                return Err(MailError::NoStartTls);
            }
            plain.ask("STARTTLS", "STARTTLS", 220).await?;
            // Whatever came along unencrypted could have been put there by somebody in between.
            if !plain.read.is_empty() {
                return Err(MailError::NoSmtp);
            }
            Session::new(out.encrypt(mailbox.host, plain.stream).await?)
        }
    };
    let offers = session.ask("the greeting", &hello, 250).await?;
    if let Some((user, password)) = mailbox.sign_in {
        session.sign_in(&offers, user, password).await?;
    }
    let from = format!("MAIL FROM:<{}>", mailbox.from);
    session.ask("the sender", &from, 250).await?;
    let mut refused = Vec::new();
    for to in mailbox.to {
        match session
            .ask("a recipient", &format!("RCPT TO:<{to}>"), 250)
            .await
        {
            Ok(_) => {}
            Err(MailError::Refused { code, reason, .. }) => {
                let to = to.clone();
                refused.push(MailError::Recipient { to, code, reason });
            }
            Err(error) => return Err(error),
        }
    }
    if refused.len() == mailbox.to.len() {
        if let Some(first) = refused.into_iter().next() {
            return Err(first);
        }
        return Err(MailError::NoSmtp);
    }
    session.ask("the mail", "DATA", 354).await?;
    let mut message = message(mailbox, subject, text, now_ms)?;
    message.push_str("\r\n.");
    session.ask("the mail", &message, 250).await?;
    // It is delivered; whether the goodbye arrives does not matter.
    let _ = session.write("QUIT").await;
    Ok(refused)
}

struct Session {
    stream: BoxStream,
    /// Read and not used yet.
    read: Vec<u8>,
    /// Taken out of whatever the server says: it could echo them.
    secrets: Vec<Zeroizing<String>>,
}

impl Session {
    fn new(stream: BoxStream) -> Self {
        Self {
            stream,
            read: Vec::new(),
            secrets: Vec::new(),
        }
    }

    async fn write(&mut self, line: &str) -> Result<(), OutgoingError> {
        let line = Zeroizing::new(format!("{line}\r\n"));
        let written = async {
            self.stream.write_all(line.as_bytes()).await?;
            self.stream.flush().await
        };
        written.await.map_err(OutgoingError::Broken)
    }

    /// The lines of one reply without their code.
    async fn reply(&mut self) -> Result<(u16, Vec<String>), MailError> {
        let mut lines = Vec::new();
        let mut taken = 0;
        loop {
            let line = loop {
                if let Some(end) = self.read.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<u8> = self.read.drain(..=end).collect();
                    break String::from_utf8_lossy(&line).trim_end().to_owned();
                }
                if self.read.len() > MAX_REPLY_BYTES {
                    return Err(MailError::NoSmtp);
                }
                let mut buffer = [0; 1024];
                let count = self.stream.read(&mut buffer).await;
                match count.map_err(OutgoingError::Broken)? {
                    0 => return Err(MailError::NoSmtp),
                    count => self.read.extend_from_slice(&buffer[..count]),
                }
            };
            taken += line.len();
            let code = line.get(..3).and_then(|code| code.parse::<u16>().ok());
            let (Some(code), true) = (code, taken <= MAX_REPLY_BYTES) else {
                return Err(MailError::NoSmtp);
            };
            lines.push(line.get(4..).unwrap_or_default().to_owned());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, lines));
            }
        }
    }

    async fn expect(&mut self, step: &'static str, code: u16) -> Result<Vec<String>, MailError> {
        let (got, lines) = self.reply().await?;
        // 251 instead of 250 for a recipient: the server forwards the mail.
        if got == code || (got == 251 && code == 250) {
            return Ok(lines);
        }
        let mut reason = lines.join(" ");
        for secret in &self.secrets {
            reason = reason.replace(secret.as_str(), "...");
        }
        let reason: String = reason
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_REASON_CHARS)
            .collect();
        Err(MailError::Refused {
            step,
            code: got,
            reason,
        })
    }

    async fn ask(
        &mut self,
        step: &'static str,
        line: &str,
        code: u16,
    ) -> Result<Vec<String>, MailError> {
        self.write(line).await?;
        self.expect(step, code).await
    }

    async fn sign_in(
        &mut self,
        offers: &[String],
        user: &str,
        password: &str,
    ) -> Result<(), MailError> {
        let ways: Vec<String> = offers
            .iter()
            .filter_map(|line| {
                line.to_ascii_uppercase()
                    .strip_prefix("AUTH ")
                    .map(str::to_owned)
            })
            .flat_map(|ways| {
                ways.split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect();
        let encode = |text: &str| Zeroizing::new(BASE64_STANDARD.encode(text));
        let both = encode(&Zeroizing::new(format!("\0{user}\0{password}")));
        self.secrets = vec![
            Zeroizing::new(password.to_owned()),
            both.clone(),
            encode(password),
        ];
        let step = "the sign-in";
        if ways.iter().any(|way| way == "PLAIN") {
            let line = Zeroizing::new(format!("AUTH PLAIN {}", both.as_str()));
            self.ask(step, &line, 235).await?;
        } else if ways.iter().any(|way| way == "LOGIN") {
            self.ask(step, "AUTH LOGIN", 334).await?;
            self.ask(step, &encode(user), 334).await?;
            self.ask(step, &encode(password), 235).await?;
        } else {
            return Err(MailError::NoSignIn);
        }
        Ok(())
    }
}

/// The mail with its headers (RFC 5322), lines ended with CR LF. The text is base64, so no line of
/// it can be a lone dot, too long or outside ASCII.
fn message(
    mailbox: &Mailbox<'_>,
    subject: &str,
    text: &str,
    now_ms: i64,
) -> Result<String, NoRandomness> {
    let id = secret::token()?;
    let host = mailbox.from.rsplit_once('@').map_or("localhost", |at| at.1);
    let mut mail = format!(
        "Date: {}\r\nFrom: Hangar Backup <{}>\r\nTo: {}\r\nMessage-ID: <{}@{host}>\r\nSubject: {}\r\n\
         Auto-Submitted: auto-generated\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n",
        Civil::of(now_ms).for_mail(),
        mailbox.from,
        mailbox.to.join(",\r\n "),
        &id[..32],
        encoded_words(subject),
    );
    let text = BASE64_STANDARD.encode(text.replace('\n', "\r\n"));
    for line in text.as_bytes().chunks(76) {
        mail.push_str("\r\n");
        mail.extend(line.iter().map(|byte| char::from(*byte)));
    }
    Ok(mail)
}

/// RFC 2047: at most 75 characters each, no character of the text torn apart.
fn encoded_words(text: &str) -> String {
    const MAX_BYTES: usize = 45;
    let mut words = vec![String::new()];
    for c in text.chars().filter(|c| !c.is_control()) {
        let full = |word: &String| word.len() + c.len_utf8() > MAX_BYTES;
        if words.last().is_none_or(full) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
    }
    let encoded: Vec<_> = words
        .iter()
        .map(|word| format!("=?utf-8?B?{}?=", BASE64_STANDARD.encode(word)))
        .collect();
    encoded.join("\r\n ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_gets_only_the_code_of_a_refusal() {
        let error = MailError::Refused {
            step: "a recipient",
            code: 550,
            reason: "<me@example.org> is unknown".to_owned(),
        };
        assert_eq!(error.for_log(), "the mail server refused a recipient: 550");
        assert!(error
            .to_string()
            .ends_with("550 <me@example.org> is unknown"));
    }

    #[test]
    fn nothing_gets_out_of_an_address() {
        assert!(is_address("backup+nas@mail.example.org"));
        for wrong in [
            "",
            "me",
            "@example.org",
            "me@",
            "a@b@c",
            "me@example.org>",
            "me@example.org\r\nRCPT TO:<x@y>",
            "me <me@example.org>",
            "mé@example.org",
            "a,b@example.org",
        ] {
            assert!(!is_address(wrong), "{wrong:?}");
        }
    }

    #[test]
    fn a_long_subject_stays_whole_in_short_words() {
        let subject =
            "Ungewöhnlich viele Dateien sind geändert: 文書のバックアップ (コンピューター)";
        let encoded = encoded_words(subject);
        let mut whole = String::new();
        for word in encoded.split("\r\n ") {
            assert!(word.len() <= 75, "{word}");
            let inner = word
                .strip_prefix("=?utf-8?B?")
                .and_then(|word| word.strip_suffix("?="))
                .unwrap();
            whole += str::from_utf8(&BASE64_STANDARD.decode(inner).unwrap()).unwrap();
        }
        assert_eq!(whole, subject);
    }
}

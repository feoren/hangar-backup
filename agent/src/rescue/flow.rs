//! The program from the first question to the result. Knows the console only as [`Term`] and the
//! computer only as [`Machine`], so a test can play both.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::DeviceToken;
use hangar_backup_protocol::disk::{
    DiskId, DiskInfo, DiskRefusal, RescueImage, RescueOutcome, RescueResult, RESCUE_HALF_BYTES,
};
use jiff::Timestamp;
use tokio::runtime::Handle;

use super::input::{code_count, read_code, Address, AddressProblem, CodeProblem};
use super::screen::{clean, Key, Line, List, Screen, Term};
use super::state::{self, Job, Saved};
use super::texts::{fill, KEYBOARDS, LANGUAGES, T};
use super::writing::{size, Downloads, Progress};
use crate::api::{Api, ApiError};
use crate::control::Halt;
use crate::disks::write::{self, WriteError};
use crate::disks::DiskError;
use crate::fetch::FetchError;
use crate::timing::Timing;

/// A wired network card.
#[derive(Debug, Clone, Default)]
pub struct Card {
    pub name: String,
    pub cable: bool,
    pub addresses: String,
    pub gateways: String,
}

/// A disk the stick never writes, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Never {
    pub path: String,
    /// It gave an error or no answer: nobody knows whether it is the stick.
    pub unreadable: bool,
}

/// The lines of `hangar-rescue-medium`, `path<TAB>reason`. Every path it prints is never a target,
/// whatever the reason says.
pub fn parse_never(said: &str) -> Vec<Never> {
    said.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (path, reason) = line.split_once('\t').unwrap_or((line, "stick"));
            Never {
                path: path.to_owned(),
                unreadable: reason != "stick",
            }
        })
        .collect()
}

/// The computer the stick runs on.
pub trait Machine {
    fn cards(&mut self) -> Vec<Card>;
    /// Until a card has an address, for at most the usual time.
    fn wait_for_address(&mut self);
    /// The reason when the settings are not accepted.
    fn fixed_address(
        &mut self,
        card: &str,
        address: &str,
        gateway: &str,
        name_server: &str,
    ) -> Result<(), String>;
    fn dhcp(&mut self, card: &str);
    /// In UTC.
    fn clock(&mut self) -> String;
    /// `YYYY-MM-DD` and `HH:MM` in UTC.
    fn set_clock(&mut self, date: &str, time: &str) -> Result<(), String>;
    /// Name and label.
    fn keyboards(&mut self) -> Vec<(String, String)>;
    fn set_keyboard(&mut self, name: &str);
    fn disks(&mut self) -> Vec<DiskInfo>;
    /// The disks that are never a target; `None` when that cannot be told, and then none is.
    fn never(&mut self) -> Option<Vec<Never>>;
    fn open_target(
        &mut self,
        id: &DiskId,
        never: &[DiskId],
    ) -> Result<Box<dyn write::Target>, DiskError>;
}

pub struct Config {
    pub state: PathBuf,
    /// For questions that are answered soon.
    pub timing: Timing,
    /// For the download of an image: goes on through a long break of the line.
    pub bulk: Timing,
    /// Without an answer for so long, the server counts as gone.
    pub patience: Duration,
}

impl Config {
    #[cfg(target_os = "linux")]
    pub fn new(state: PathBuf) -> Self {
        let timing = Timing {
            request_limit: Duration::from_secs(20),
            attempt_timeout: Duration::from_secs(60),
            retry_max: Duration::from_secs(5),
            ..Timing::default()
        };
        Self {
            state,
            timing,
            bulk: Timing {
                request_limit: Duration::from_secs(7 * 24 * 60 * 60),
                ..timing
            },
            patience: Duration::from_secs(10),
        }
    }
}

/// How the program ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Again,
    Restart,
    PowerOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Language,
    Keyboard,
    Network,
    Address,
    Code,
    Images,
    Disk,
    Confirm,
    Write,
    End,
}

/// The session on the server, once the code was taken.
#[derive(Clone)]
struct Session {
    address: String,
    certificate: Option<[u8; RESCUE_HALF_BYTES]>,
    token: DeviceToken,
    device_name: String,
}

/// What the last screen says.
struct Outcome {
    text: String,
    good: bool,
    note: Option<String>,
}

/// The disks that may be shown, and why each of the others is never one.
struct Targets {
    /// Each with `true` when nobody can say what it holds.
    disks: Vec<(DiskInfo, bool)>,
    never: Vec<DiskId>,
}

struct Flow<'a> {
    term: &'a mut dyn Term,
    machine: &'a mut dyn Machine,
    config: &'a Config,
    handle: Handle,
    language: usize,
    /// Typed so far, kept when a step is gone back to.
    typed_address: String,
    typed_code: String,
    address: Option<Address>,
    /// Shown on the step it belongs to, once.
    notice: Option<String>,
    session: Option<Session>,
    images: Vec<RescueImage>,
    image: Option<RescueImage>,
    disk: Option<DiskInfo>,
    /// A restore that broke off, to go on with.
    job: Option<Job>,
    outcome: Option<Outcome>,
}

enum Picked {
    Item(usize),
    Back,
    /// A letter or sign was typed.
    Other,
}

pub fn run(
    term: &mut dyn Term,
    machine: &mut dyn Machine,
    config: &Config,
    handle: Handle,
) -> Exit {
    let mut flow = Flow {
        term,
        machine,
        config,
        handle,
        language: 0,
        typed_address: String::new(),
        typed_code: String::new(),
        address: None,
        notice: None,
        session: None,
        images: Vec::new(),
        image: None,
        disk: None,
        job: None,
        outcome: None,
    };
    if let Some(saved) = state::load(&config.state) {
        flow.language = saved.language.min(LANGUAGES.len() - 1);
    }
    let mut at = At::Language;
    loop {
        at = match at {
            At::Language => flow.language(),
            At::Keyboard => flow.keyboard(),
            At::Network => flow.network(),
            At::Address => match state::load(&config.state) {
                Some(saved) => flow.resume(saved),
                None => flow.address(),
            },
            At::Code => flow.code(),
            At::Images => flow.images(),
            At::Disk => flow.disk(),
            At::Confirm => flow.confirm(),
            At::Write => flow.write(),
            At::End => return flow.end(),
        };
    }
}

fn date(seconds: i64) -> String {
    let time = Timestamp::from_second(seconds).map(|time| time.to_string());
    let time = time.unwrap_or_default();
    match (time.get(..10), time.get(11..16)) {
        (Some(day), Some(minute)) => format!("{day} {minute} UTC"),
        _ => String::new(),
    }
}

/// The characters of a serial number that are typed to confirm.
pub fn tail(serial: &str) -> String {
    let plain: Vec<char> = clean(serial)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    match plain.len() {
        0 => "OK".into(),
        length => plain[length.saturating_sub(4)..].iter().collect(),
    }
}

impl Flow<'_> {
    fn t(&self, text: T) -> &'static str {
        text.of(self.language)
    }

    /// A list to choose from below `screen`.
    fn pick(
        &mut self,
        mut screen: Screen,
        items: Vec<(String, bool)>,
        chosen: &mut usize,
        below: &dyn Fn(usize) -> Vec<Line>,
    ) -> Picked {
        if screen.keys.is_empty() {
            screen.keys = self.t(T::KeysList).to_owned();
        }
        let last = items.len().saturating_sub(1);
        *chosen = (*chosen).min(last);
        loop {
            screen.list = Some(List {
                items: items.clone(),
                chosen: *chosen,
            });
            screen.below = below(*chosen);
            self.term.draw(&screen);
            match self.term.key(None) {
                Some(Key::Up) => *chosen = chosen.saturating_sub(1),
                Some(Key::Down) => *chosen = (*chosen + 1).min(last),
                Some(Key::Enter) if items.get(*chosen).is_some_and(|item| item.1) => {
                    return Picked::Item(*chosen)
                }
                Some(Key::Escape) => return Picked::Back,
                Some(Key::Char(_)) => return Picked::Other,
                _ => {}
            }
        }
    }

    /// A menu of a few actions; `None` to go back.
    fn menu(&mut self, screen: Screen, items: &[T]) -> Option<usize> {
        let items: Vec<_> = items
            .iter()
            .map(|t| (self.t(*t).to_owned(), true))
            .collect();
        let mut chosen = 0;
        loop {
            match self.pick(screen.clone(), items.clone(), &mut chosen, &|_| Vec::new()) {
                Picked::Item(number) => return Some(number),
                Picked::Back => return None,
                Picked::Other => {}
            }
        }
    }

    /// A line of text; `None` to go back. `screen` shows what stands above it for what was typed.
    fn input(&mut self, typed: &mut String, screen: &dyn Fn(&str) -> Screen) -> Option<()> {
        loop {
            let mut frame = screen(typed);
            frame.above.push(Line::plain(""));
            frame.above.push(Line::strong(format!("> {typed}_")));
            if frame.keys.is_empty() {
                frame.keys = self.t(T::KeysInput).to_owned();
            }
            self.term.draw(&frame);
            match self.term.key(None) {
                Some(Key::Enter) => return Some(()),
                Some(Key::Escape) => return None,
                Some(Key::Backspace) => {
                    typed.pop();
                }
                Some(Key::Char(c)) if !c.is_control() && typed.chars().count() < 200 => {
                    typed.push(c);
                }
                _ => {}
            }
        }
    }

    fn wait_screen(&mut self, title: T, text: T) {
        let screen = Screen::new(self.t(title)).say(self.t(text));
        self.term.draw(&screen);
    }

    fn language(&mut self) -> At {
        let title = format!("{} | {}", T::Language.of(0), T::Language.of(1));
        let items = LANGUAGES.iter().map(|name| ((*name).to_owned(), true));
        let mut chosen = self.language;
        match self.pick(Screen::new(title), items.collect(), &mut chosen, &|_| {
            Vec::new()
        }) {
            Picked::Item(language) => {
                self.language = language;
                At::Keyboard
            }
            _ => At::Language,
        }
    }

    fn keyboard(&mut self) -> At {
        let keyboards = self.machine.keyboards();
        if keyboards.is_empty() {
            return At::Network;
        }
        let items: Vec<_> = keyboards
            .iter()
            .map(|(_, label)| (label.clone(), true))
            .collect();
        let mut chosen = keyboards
            .iter()
            .position(|(name, _)| name == KEYBOARDS[self.language])
            .unwrap_or(0);
        let screen = Screen::new(self.t(T::Keyboard));
        loop {
            match self.pick(screen.clone(), items.clone(), &mut chosen, &|_| Vec::new()) {
                Picked::Item(number) => {
                    self.machine.set_keyboard(&keyboards[number].0);
                    return At::Network;
                }
                Picked::Back => return At::Language,
                Picked::Other => {}
            }
        }
    }

    fn wait_for_address(&mut self) {
        self.wait_screen(T::Network, T::Waiting);
        self.machine.wait_for_address();
    }

    fn network(&mut self) -> At {
        let mut waited = false;
        loop {
            let cards = self.machine.cards();
            let title = Screen::new(self.t(T::Network));
            if cards.iter().all(|card| !card.cable) {
                let text = match cards.is_empty() {
                    true => T::NoCard,
                    false => T::NoCable,
                };
                match self.menu(title.warn(self.t(text)), &[T::TryAgain]) {
                    Some(_) => continue,
                    None => return At::Keyboard,
                }
            }
            let connected = cards.iter().any(|card| !card.addresses.is_empty());
            if !connected && !waited {
                self.wait_for_address();
                waited = true;
                continue;
            }
            let mut screen = title;
            for card in &cards {
                let cable = if card.cable { self.t(T::Cable) } else { "-" };
                screen = screen.say(format!(
                    "{}  {cable}  {}  {}",
                    card.name, card.addresses, card.gateways
                ));
            }
            let items: &[T] = match connected {
                true => &[T::GoOn, T::FixedAddress, T::TryAgain],
                false => {
                    screen = screen.warn(self.t(T::NoDhcp));
                    &[T::TryAgain, T::FixedAddress]
                }
            };
            match self.menu(screen, items).map(|number| items[number]) {
                Some(T::GoOn) => return At::Address,
                Some(T::FixedAddress) => self.fixed_address(&cards),
                Some(_) => {
                    if let Some(card) = cards.iter().find(|card| card.cable) {
                        self.machine.dhcp(&card.name);
                        self.wait_for_address();
                    }
                }
                None => return At::Keyboard,
            }
        }
    }

    fn fixed_address(&mut self, cards: &[Card]) {
        let Some(card) = cards.iter().find(|card| card.cable) else {
            return;
        };
        let title = self.t(T::FixedAddress);
        let mut answers = [String::new(), String::new(), String::new()];
        let questions = [T::AddressBits, T::Gateway, T::NameServer];
        let mut at = 0;
        while at < questions.len() {
            let question = self.t(questions[at]);
            let screen = Screen::new(title).say(card.name.clone()).say(question);
            let mut typed = std::mem::take(&mut answers[at]);
            let done = self.input(&mut typed, &|_| screen.clone());
            answers[at] = typed.trim().to_owned();
            match done {
                Some(()) => at += 1,
                None if at == 0 => return,
                None => at -= 1,
            }
        }
        let or_none = |text: &str| match text {
            "" => "-".to_owned(),
            text => text.to_owned(),
        };
        let [address, gateway, server] = answers;
        let set =
            self.machine
                .fixed_address(&card.name, &address, &or_none(&gateway), &or_none(&server));
        match set {
            Ok(()) => self.wait_for_address(),
            Err(reason) => {
                let screen = Screen::new(title).warn(fill(self.t(T::NotTaken), &[&reason]));
                self.menu(screen, &[T::GoOn]);
            }
        }
    }

    fn resume(&mut self, saved: Saved) -> At {
        let mut screen =
            Screen::new(self.t(T::ServerTitle)).say(fill(self.t(T::Resume), &[&saved.device_name]));
        if saved.job.is_some() {
            screen = screen.say(self.t(T::ResumeWrite));
        }
        match self.menu(screen, &[T::GoOn, T::StartOver]) {
            Some(0) => {
                self.session = Some(Session {
                    address: saved.address,
                    certificate: saved.certificate,
                    token: DeviceToken(saved.token),
                    device_name: saved.device_name,
                });
                self.job = saved.job;
                At::Images
            }
            Some(_) => {
                state::forget(&self.config.state);
                At::Address
            }
            None => At::Network,
        }
    }

    fn address(&mut self) -> At {
        let mut typed = std::mem::take(&mut self.typed_address);
        let mut screen = Screen::new(self.t(T::ServerTitle)).say(self.t(T::ServerHelp));
        if let Some(notice) = self.notice.take() {
            screen = screen.warn(notice);
        }
        let done = self.input(&mut typed, &|_| screen.clone());
        let address = Address::read(&typed);
        self.typed_address = typed;
        if done.is_none() {
            return At::Network;
        }
        match address {
            Ok(address) => {
                self.address = Some(address);
                At::Code
            }
            Err(problem) => {
                let text = match problem {
                    AddressProblem::Plain => T::NoPlain,
                    AddressProblem::Bad => T::BadAddress,
                };
                self.notice = Some(self.t(text).to_owned());
                At::Address
            }
        }
    }

    fn code(&mut self) -> At {
        // Also here after a session ended: then the address is that of the session.
        if self.address.is_none() {
            let known = self.session.as_ref().map(|session| session.address.clone());
            self.address = known.and_then(|address| Address::read(&address).ok());
        }
        let Some(address) = self.address.clone() else {
            return At::Address;
        };
        let mut typed = std::mem::take(&mut self.typed_code);
        let mut base = Screen::new(self.t(T::CodeTitle)).say(self.t(T::CodeHelp));
        if let Some(notice) = self.notice.take() {
            base = base.warn(notice);
        }
        let count = self.t(T::CodeCount);
        let done = self.input(&mut typed, &|typed| {
            base.clone()
                .say(fill(count, &[&code_count(typed).to_string()]))
        });
        if done.is_none() {
            return At::Address;
        }
        let key = read_code(&typed);
        self.typed_code = typed;
        let key = match key {
            Ok(key) => key,
            Err(problem) => {
                let (text, number) = match problem {
                    CodeProblem::Group(n) => (T::CodeGroup, n),
                    CodeProblem::Character(n) => (T::CodeLetter, n),
                    CodeProblem::Count(n) => (T::CodeShort, n),
                };
                self.notice = Some(fill(self.t(text), &[&number.to_string()]));
                return At::Code;
            }
        };
        self.wait_screen(T::ServerTitle, T::Connecting);
        let (api, found) = match self.verify(&address, key.fingerprint) {
            Ok(verified) => verified,
            Err(next) => return next,
        };
        // Only now, to a server whose certificate has been checked, the code is sent.
        match self.handle.block_on(api.rescue_session(key.code())) {
            Ok(session) => {
                self.typed_code.clear();
                self.session = Some(Session {
                    address: found,
                    certificate: key.fingerprint,
                    token: DeviceToken(session.token.0),
                    device_name: session.device_name,
                });
                self.remember();
                At::Images
            }
            Err(error) => {
                self.notice = Some(match error.status() {
                    Some(403) => self.t(T::CodeRefused).to_owned(),
                    Some(429) => self.t(T::TooMany).to_owned(),
                    _ => fill(self.t(T::ServerError), &[&error.to_string()]),
                });
                At::Code
            }
        }
    }

    /// The first of the places where the server may be that answers with a certificate that fits.
    /// Nothing but a question for its health is sent here.
    fn verify(
        &mut self,
        address: &Address,
        certificate: Option<[u8; RESCUE_HALF_BYTES]>,
    ) -> Result<(Api, String), At> {
        let mut refused = None;
        let mut failed = None;
        for candidate in address.candidates(certificate.is_some()) {
            let api = Api::rescue(&candidate, certificate, None, self.config.timing);
            let answered = api.and_then(|api| {
                self.handle.block_on(api.health())?;
                Ok(api)
            });
            match answered {
                Ok(api) => return Ok((api, candidate)),
                Err(ApiError::Network(why)) if why.to_ascii_lowercase().contains("certificate") => {
                    refused.get_or_insert(why.to_ascii_lowercase());
                }
                Err(error) => {
                    // A server that answered says more than a port nobody listens on.
                    if failed.is_none() || matches!(error, ApiError::Protocol) {
                        failed = Some(error);
                    }
                }
            }
        }
        if let Some(why) = refused {
            let timed = ["expired", "not valid yet", "notvalidyet"];
            if certificate.is_none() && timed.iter().any(|word| why.contains(word)) {
                return Err(self.clock());
            }
            let text = match certificate {
                Some(_) => T::WrongServer,
                None => T::Untrusted,
            };
            self.notice = Some(self.t(text).to_owned());
        } else {
            self.notice = Some(match failed {
                Some(ApiError::Protocol) => self.t(T::OtherVersion).to_owned(),
                Some(error @ ApiError::Tls(_)) => {
                    fill(self.t(T::ServerError), &[&error.to_string()])
                }
                _ => self.t(T::NoServer).to_owned(),
            });
        }
        Err(At::Address)
    }

    fn clock(&mut self) -> At {
        let text = fill(self.t(T::ClockWrong), &[&self.machine.clock()]);
        let screen = Screen::new(self.t(T::ServerTitle)).warn(text);
        if self.menu(screen, &[T::SetClock, T::GoOn]) != Some(0) {
            return At::Address;
        }
        let screen = Screen::new(self.t(T::SetClock)).say(self.t(T::ClockInput));
        let mut typed = String::new();
        if self.input(&mut typed, &|_| screen.clone()).is_some() {
            let mut words = typed.split_whitespace();
            let day = words.next().unwrap_or_default();
            let time = words.next().unwrap_or_default();
            if let Err(reason) = self.machine.set_clock(day, time) {
                self.notice = Some(fill(self.t(T::NotTaken), &[&reason]));
            }
        }
        At::Code
    }

    fn remember(&mut self) {
        if let Some(session) = &self.session {
            let saved = Saved {
                language: self.language,
                address: session.address.clone(),
                certificate: session.certificate,
                token: session.token.0.clone(),
                device_name: session.device_name.clone(),
                job: self.job.clone(),
            };
            // Without it only a restart of the program needs a new code.
            let _ = state::save(&self.config.state, &saved);
        }
    }

    fn api(&self, timing: Timing) -> Result<Api, ApiError> {
        let session = self.session.as_ref().ok_or(ApiError::Token)?;
        Api::rescue(
            &session.address,
            session.certificate,
            Some(session.token.clone()),
            timing,
        )
    }

    /// The session is gone; a restore that broke off stays to go on with.
    fn session_over(&mut self) -> At {
        self.notice = Some(self.t(T::SessionOver).to_owned());
        state::forget(&self.config.state);
        At::Code
    }

    fn images(&mut self) -> At {
        self.wait_screen(T::ServerTitle, T::Connecting);
        let asked = self
            .api(self.config.timing)
            .and_then(|api| self.handle.block_on(api.rescue_images()));
        let name = self
            .session
            .as_ref()
            .map_or_else(String::new, |session| session.device_name.clone());
        let title = fill(self.t(T::Backups), &[&name]);
        match asked {
            Ok(images) => self.images = images.images,
            Err(ApiError::Removed) => return self.session_over(),
            Err(error) => {
                let text = match error.is_break() {
                    true => self.t(T::NoServer).to_owned(),
                    false => fill(self.t(T::ServerError), &[&error.to_string()]),
                };
                let screen = Screen::new(title).warn(text);
                return match self.menu(screen, &[T::TryAgain, T::StartOver]) {
                    Some(0) => At::Images,
                    Some(_) => self.start_over(),
                    None => At::Network,
                };
            }
        }
        // A restore that broke off goes on: to the same disk, after confirming it once more.
        if let Some(job) = self.job.clone() {
            let image = self
                .images
                .iter()
                .find(|image| **image == job.image)
                .cloned();
            let disk = self.targets().and_then(|targets| {
                let free = targets.disks.into_iter();
                free.filter(|(disk, unreadable)| !unreadable && disk.id == job.disk)
                    .map(|(disk, _)| disk)
                    .next()
            });
            match (image, disk) {
                (Some(image), Some(disk)) => {
                    self.image = Some(image);
                    self.disk = Some(disk);
                    return At::Confirm;
                }
                _ => self.job = None,
            }
        }
        if self.images.is_empty() {
            let screen = Screen::new(title).warn(self.t(T::NoBackups));
            return match self.menu(screen, &[T::TryAgain, T::StartOver]) {
                Some(0) => At::Images,
                _ => self.start_over(),
            };
        }
        // Only the image of a whole disk says the sector size a disk needs.
        let items: Vec<_> = self
            .images
            .iter()
            .map(|image| {
                let mut line = format!(
                    "{}  {:>9}  {}",
                    date(image.snapshot_at),
                    size(image.bytes),
                    image.job_name
                );
                let whole = image.disk.is_some();
                if !whole {
                    line = format!("{}: {line}", self.t(T::RefusedNotDisk));
                }
                (line, whole)
            })
            .collect();
        let mut chosen = 0;
        loop {
            let screen = Screen::new(title.clone());
            match self.pick(screen, items.clone(), &mut chosen, &|_| Vec::new()) {
                Picked::Item(number) => {
                    self.image = Some(self.images[number].clone());
                    return At::Disk;
                }
                Picked::Back => return self.start_over(),
                Picked::Other => {}
            }
        }
    }

    fn start_over(&mut self) -> At {
        state::forget(&self.config.state);
        self.session = None;
        self.job = None;
        At::Address
    }

    /// `None` when the stick cannot tell which disks are never to be written: then none is offered.
    fn targets(&mut self) -> Option<Targets> {
        let disks = self.machine.disks();
        // Asked every time: USB disks appear late, and the stick may be plugged in again.
        let never = self.machine.never()?;
        let mut targets = Targets {
            disks: Vec::new(),
            never: Vec::new(),
        };
        for disk in disks {
            match never.iter().find(|never| never.path == disk.path) {
                Some(found) => {
                    targets.never.push(disk.id.clone());
                    // The stick is not shown at all; a broken disk is, so it is not missed.
                    if found.unreadable {
                        targets.disks.push((disk, true));
                    }
                }
                None => targets.disks.push((disk, false)),
            }
        }
        Some(targets)
    }

    fn refusal(&self, disk: &DiskInfo, unreadable: bool, need: u64) -> Option<T> {
        if unreadable {
            return Some(T::RefusedUnreadable);
        }
        match disk.no_restore {
            Some(DiskRefusal::NoIdentity) => Some(T::RefusedIdentity),
            Some(DiskRefusal::InUse) => Some(T::RefusedInUse),
            Some(DiskRefusal::System) => Some(T::RefusedSystem),
            Some(DiskRefusal::ReadOnly) => Some(T::RefusedReadOnly),
            Some(_) => Some(T::RefusedOther),
            None if disk.system => Some(T::RefusedSystem),
            None if disk.id.bytes < need => Some(T::RefusedSmall),
            None => None,
        }
    }

    /// Where a disk is, what it is and what lies on it.
    fn details(&self, disk: &DiskInfo) -> Vec<Line> {
        let mut lines = vec![
            Line::plain(format!(
                "{}  {}  {}",
                disk.path,
                size(disk.id.bytes),
                disk.model
            )),
            Line::plain(format!("{}: {}", self.t(T::Serial), disk.id.serial)),
        ];
        if disk.partitions.is_empty() {
            lines.push(Line::plain(self.t(T::Empty)));
        }
        lines.extend(disk.partitions.iter().take(4).map(|part| {
            Line::plain(format!(
                "  {}: {:>9}  {}",
                part.number,
                size(part.bytes),
                part.file_system.as_deref().unwrap_or("?")
            ))
        }));
        if disk.partitions.len() > 4 {
            lines.push(Line::plain(format!("  ... {}", disk.partitions.len())));
        }
        lines
    }

    fn disk(&mut self) -> At {
        let Some(image) = self.image.clone() else {
            return At::Images;
        };
        // Never chosen beforehand, whatever the server says about the disk of the backup.
        let mut chosen = 0;
        loop {
            let targets = self.targets();
            let mut screen = Screen::new(self.t(T::DiskTitle));
            screen.keys = self.t(T::DiskKeys).to_owned();
            let problem = match &targets {
                None => Some(T::DisksUnknown),
                Some(targets) if targets.disks.is_empty() => Some(T::NoDisks),
                Some(_) => None,
            };
            let disks = targets.map(|targets| targets.disks).unwrap_or_default();
            let picked = if let Some(problem) = problem {
                match self.menu(screen.warn(self.t(problem)), &[T::TryAgain]) {
                    Some(_) => Picked::Other,
                    None => Picked::Back,
                }
            } else {
                let items = disks
                    .iter()
                    .map(|(disk, unreadable)| {
                        let mut line = format!(
                            "{:>9}  {}  {}",
                            size(disk.id.bytes),
                            disk.model,
                            disk.id.serial
                        );
                        let refused = self.refusal(disk, *unreadable, image.bytes);
                        if let Some(reason) = refused {
                            line = format!("{}: {}", self.t(reason), line.trim_start());
                        }
                        (line, refused.is_none())
                    })
                    .collect();
                let below: Vec<Vec<Line>> = disks
                    .iter()
                    .map(|(disk, _)| {
                        let mut lines = self.details(disk);
                        let source = image.disk.as_ref();
                        if source.is_some_and(|source| source.serial == disk.id.serial) {
                            lines.push(Line::strong(self.t(T::SameAsSource)));
                        }
                        lines
                    })
                    .collect();
                self.pick(screen, items, &mut chosen, &|at| {
                    below.get(at).cloned().unwrap_or_default()
                })
            };
            match picked {
                Picked::Item(number) => {
                    self.disk = disks.get(number).map(|(disk, _)| disk.clone());
                    return At::Confirm;
                }
                Picked::Back => {
                    self.job = None;
                    return At::Images;
                }
                Picked::Other => {}
            }
        }
    }

    fn confirm(&mut self) -> At {
        let (Some(image), Some(disk), Some(session)) =
            (self.image.clone(), self.disk.clone(), self.session.clone())
        else {
            return At::Images;
        };
        let wanted = tail(&disk.id.serial);
        let mut screen = Screen::new(self.t(T::ConfirmTitle))
            .say(format!("{}: {}", self.t(T::Backup), session.device_name))
            .say(format!(
                "  {}  {}  {}",
                date(image.snapshot_at),
                size(image.bytes),
                image.job_name
            ))
            .say(format!("{}:", self.t(T::Disk)));
        screen.above.extend(self.details(&disk));
        screen = screen
            .warn(self.t(T::AllLost))
            .say(fill(self.t(T::TypeSerial), &[&wanted]));
        if let Some(notice) = self.notice.take() {
            screen = screen.warn(notice);
        }
        let mut typed = String::new();
        if self.input(&mut typed, &|_| screen.clone()).is_none() {
            self.job = None;
            return At::Disk;
        }
        if typed.trim().eq_ignore_ascii_case(&wanted) {
            At::Write
        } else {
            self.notice = Some(self.t(T::NoMatch).to_owned());
            At::Confirm
        }
    }

    fn end_with(&mut self, text: String, good: bool) -> At {
        self.outcome = Some(Outcome {
            text,
            good,
            note: None,
        });
        At::End
    }

    /// Tells the server, for the history of restores.
    fn report(&mut self, image: &RescueImage, disk: &DiskId, outcome: RescueOutcome) -> bool {
        let result = RescueResult {
            disk: disk.clone(),
            outcome,
        };
        self.api(self.config.timing)
            .and_then(|api| {
                self.handle
                    .block_on(api.rescue_result(image.snapshot_id, &result))
            })
            .is_ok()
    }

    fn write(&mut self) -> At {
        let (Some(image), Some(disk)) = (self.image.clone(), self.disk.clone()) else {
            return At::Images;
        };
        let resume = self
            .job
            .as_ref()
            .filter(|job| job.image == image && job.disk == disk.id)
            .map_or(0, |job| job.block);
        self.job = Some(Job {
            image: image.clone(),
            disk: disk.id.clone(),
            block: resume,
        });
        self.remember();
        let failed = match self.restore(&image, &disk, resume) {
            Ok(bytes) => {
                let told = self.report(&image, &disk.id, RescueOutcome::Restored { bytes });
                self.job = None;
                state::forget(&self.config.state);
                let at = self.end_with(self.t(T::Done).to_owned(), true);
                let mut note = self.t(T::Next).to_owned();
                if !told {
                    note = format!("{note} {}", self.t(T::NotTold));
                }
                if let Some(outcome) = &mut self.outcome {
                    outcome.note = Some(note);
                }
                return at;
            }
            Err(failed) => failed,
        };
        let message = failed.to_string();
        let text = match failed {
            Failed::Open(error) => {
                self.job = None;
                self.remember();
                let screen = Screen::new(self.t(T::DiskTitle))
                    .warn(fill(self.t(T::DiskError), &[&error.to_string()]));
                self.menu(screen, &[T::GoOn]);
                return At::Disk;
            }
            Failed::Unsafe => {
                let screen = Screen::new(self.t(T::DiskTitle)).warn(self.t(T::DisksUnknown));
                self.menu(screen, &[T::GoOn]);
                return At::Disk;
            }
            Failed::Write(error) => match error {
                WriteError::Fetch(FetchError::Api(ApiError::Removed))
                | WriteError::Stopped(ApiError::Removed) => return self.session_over(),
                WriteError::Stopped(ApiError::Halted(Halt::Cancelled))
                | WriteError::Fetch(FetchError::Api(ApiError::Halted(Halt::Cancelled))) => {
                    self.t(T::Aborted).to_owned()
                }
                WriteError::Fetch(FetchError::Api(error)) | WriteError::Stopped(error) => {
                    // Kept: the server may take it up again.
                    let screen = Screen::new(self.t(T::Writing))
                        .warn(fill(self.t(T::ServerError), &[&error.to_string()]));
                    return match self.menu(screen, &[T::TryAgain, T::StartOver]) {
                        Some(0) => At::Confirm,
                        _ => self.start_over(),
                    };
                }
                WriteError::Fetch(FetchError::Damaged) | WriteError::List => {
                    self.t(T::Damaged).to_owned()
                }
                WriteError::Differs { .. } => self.t(T::Differs).to_owned(),
                WriteError::Sector { .. } => self.t(T::Sectors).to_owned(),
                WriteError::TooSmall { .. } => self.t(T::RefusedSmall).to_owned(),
                other => fill(self.t(T::DiskError), &[&other.to_string()]),
            },
        };
        let outcome = RescueOutcome::Failed {
            message,
            reason: None,
        };
        self.report(&image, &disk.id, outcome);
        self.job = None;
        self.remember();
        self.end_with(text, false)
    }

    fn restore(
        &mut self,
        image: &RescueImage,
        disk: &DiskInfo,
        resume: u64,
    ) -> Result<u64, Failed> {
        let label = format!(
            "{}  {}  {}",
            size(disk.id.bytes),
            disk.model,
            disk.id.serial
        );
        let api = self
            .api(self.config.bulk)
            .map_err(|error| Failed::Write(WriteError::Stopped(error)))?;
        // Asked again right before: never the stick itself, nor a disk that cannot be read.
        let targets = self.targets().ok_or(Failed::Unsafe)?;
        let mut target = self
            .machine
            .open_target(&disk.id, &targets.never)
            .map_err(Failed::Open)?;
        let path = self.config.state.clone();
        let mut saved = state::load(&path);
        let ui = RefCell::new(Progress::new(
            self.term,
            self.language,
            label,
            image.bytes,
            self.config.patience,
        ));
        // Drawn before anything is asked.
        let mut pages = Downloads::new(api, self.handle.clone(), image.snapshot_id, &ui);
        let plan = write::prepare(&mut pages, target.len(), target.sector())?;
        let mut kept = Instant::now();
        let mut reached = resume;
        let written = write::write(&mut pages, target.as_mut(), &plan, resume, &mut |step| {
            if step.phase == write::Phase::Writing {
                // Never less than an earlier try got to.
                reached = reached.max(step.block);
                if kept.elapsed() >= Duration::from_secs(1) {
                    kept = Instant::now();
                    if let Some(saved) = &mut saved {
                        if let Some(job) = &mut saved.job {
                            job.block = reached;
                            let _ = state::save(&path, saved);
                        }
                    }
                }
            }
            ui.borrow_mut().step(step)
        });
        drop(pages);
        if let Some(job) = &mut self.job {
            job.block = reached;
        }
        self.remember();
        written?;
        Ok(plan.bytes)
    }

    fn end(&mut self) -> Exit {
        let outcome = self.outcome.take().unwrap_or(Outcome {
            text: String::new(),
            good: false,
            note: None,
        });
        let mut screen = Screen::new("Rescue");
        screen = match outcome.good {
            true => screen.say(outcome.text),
            false => screen.warn(outcome.text),
        };
        if let Some(note) = outcome.note {
            screen = screen.say("").say(note);
        }
        loop {
            match self.menu(screen.clone(), &[T::Restart, T::PowerOff, T::Another]) {
                Some(0) => return Exit::Restart,
                Some(1) => return Exit::PowerOff,
                Some(_) => return Exit::Again,
                None => {}
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum Failed {
    #[error("{0}")]
    Open(DiskError),
    #[error("it cannot be told which disks may be written")]
    Unsafe,
    #[error("{0}")]
    Write(#[from] WriteError),
}

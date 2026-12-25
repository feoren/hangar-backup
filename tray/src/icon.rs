//! The icon itself and the loop that keeps it current.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use hangar_backup_agent::{
    agent_alive, ask_for_backup, ask_for_pause, default_dir, platform, read_journal, read_status,
    system, Asked, Journal, Link, PauseFor, Status, DIR_VARIABLE,
};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::WebContext;

use crate::desktop;
use crate::reminder::{self, Memory, Outage, Watch};
use crate::texts::{shows_pause, Texts};
use crate::window::Window;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

const APP: &str = "Hangar Backup";
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How long the agent may take to answer, and a backup it took to show in the journal.
const SHOWS_WITHIN: Duration = Duration::from_secs(10);
/// After the start of the icon the agent gets this long to catch up before anything is reminded of.
const CATCH_UP: Duration = Duration::from_secs(10 * 60);

/// What the loop hears of besides time and the window.
pub enum Signal {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    /// The page of the window can be shown something.
    Ready,
    /// The page asks to be closed, as with the Escape key.
    Close,
    /// The page asks for a backup of this job.
    Start(i64),
    /// What the agent said to it; `None` when it did not answer.
    Answered(i64, Option<Asked>),
    /// The page asks to pause the backups, or to go on with `None`.
    Pause(Option<PauseFor>),
    /// What the agent said to that.
    PauseAnswered(Option<Asked>),
}

/// The word of the page or the id of a menu entry: a pause, or `Some(None)` to go on.
pub fn pause_wish(word: &str) -> Option<Option<PauseFor>> {
    match word {
        "pause:hour" => Some(Some(PauseFor::Hour)),
        "pause:morning" => Some(Some(PauseFor::Morning)),
        "pause:open" => Some(Some(PauseFor::Open)),
        "resume" => Some(None),
        _ => None,
    }
}

/// What the menu offers about pauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    /// The agent takes none, or does not run.
    Nothing,
    Pause,
    Resume,
}

fn offer(status: Status, journal: Option<&Journal>) -> Offer {
    match journal {
        Some(journal) if status != Status::Idle && journal.can_pause => match journal.pause {
            Some(_) => Offer::Resume,
            None => Offer::Pause,
        },
        _ => Offer::Nothing,
    }
}

struct Wish {
    job: i64,
    /// The last step: it was asked for, or taken.
    since: Instant,
    taken: bool,
}

/// The backups somebody asked for in the window, until they show in the journal.
#[derive(Default)]
struct Wishes {
    open: Vec<Wish>,
    /// The job of the last one that came to nothing, and the key of the text about it.
    note: Option<(i64, &'static str)>,
}

impl Wishes {
    /// `false` when this one is asked for already.
    fn add(&mut self, job: i64, now: Instant) -> bool {
        self.note = None;
        let new = self.open.iter().all(|wish| wish.job != job);
        if new {
            self.open.push(Wish {
                job,
                since: now,
                taken: false,
            });
        }
        new
    }

    fn answered(&mut self, job: i64, answer: Option<Asked>, now: Instant) {
        let note = match answer {
            Some(Asked::Queued) => {
                for wish in self.open.iter_mut().filter(|wish| wish.job == job) {
                    (wish.since, wish.taken) = (now, true);
                }
                return;
            }
            // It runs or waits, as was wished.
            Some(Asked::Busy) => None,
            Some(Asked::Soon) => Some("noteSoon"),
            Some(Asked::HooksSoon) => Some("noteHooksSoon"),
            Some(Asked::Unknown) => Some("noteUnknown"),
            Some(Asked::Paused) => Some("notePaused"),
            // `Done` answers no wish for a backup.
            Some(Asked::Done) | None => Some("noteFailed"),
        };
        if let Some(note) = note {
            self.note = Some((job, note));
        }
        self.open.retain(|wish| wish.job != job);
    }

    /// Forgets what the journal shows by now, and what never came.
    fn look(&mut self, journal: Option<&Journal>, now: Instant) {
        let note = &mut self.note;
        self.open.retain(|wish| {
            let shows = journal.is_some_and(|journal| {
                let mut lines = journal.jobs.iter();
                lines.any(|line| line.id == wish.job && (line.running || line.waiting))
            });
            let over = now.duration_since(wish.since) >= SHOWS_WITHIN;
            if over && !wish.taken && !shows {
                *note = Some((wish.job, "noteFailed"));
            }
            !(over || wish.taken && shows)
        });
    }

    fn jobs(&self) -> Vec<i64> {
        self.open.iter().map(|wish| wish.job).collect()
    }
}

/// Asks the agent on a thread of its own: the window must not stand still meanwhile.
fn ask(proxy: &EventLoopProxy<Signal>, dir: PathBuf, job: i64) {
    let answer_to = proxy.clone();
    let asking = std::thread::Builder::new()
        .name("ask".into())
        .spawn(move || {
            let answer = ask_for_backup(&dir, job);
            if let Err(error) = &answer {
                eprintln!("hangar-backup-tray: the agent does not answer: {error}");
            }
            let _ = answer_to.send_event(Signal::Answered(job, answer.ok()));
        });
    if asking.is_err() {
        // Fails only when the loop has ended.
        let _ = proxy.send_event(Signal::Answered(job, None));
    }
}

/// As [`ask`], for a pause.
fn ask_pause(proxy: &EventLoopProxy<Signal>, dir: PathBuf, pause: Option<PauseFor>) {
    let answer_to = proxy.clone();
    let asking = std::thread::Builder::new()
        .name("ask".into())
        .spawn(move || {
            let answer = ask_for_pause(&dir, pause);
            if let Err(error) = &answer {
                eprintln!("hangar-backup-tray: the agent does not answer: {error}");
            }
            let _ = answer_to.send_event(Signal::PauseAnswered(answer.ok()));
        });
    if asking.is_err() {
        let _ = proxy.send_event(Signal::PauseAnswered(None));
    }
}

/// Shows the icon until somebody closes it. Returns at once when there is one already.
pub fn show() -> anyhow::Result<()> {
    let own = default_dir(platform(), &|name| std::env::var_os(name))
        .with_context(|| format!("no folder for the agent's data; set {DIR_VARIABLE}"))?;
    fs::create_dir_all(&own)?;
    let Some(only_one) = lock(&own)? else {
        return Ok(());
    };
    let service = system::Layout::system().map(|layout| layout.status).ok();
    let service_dir = service.clone();
    let mut watch = Watch::default();
    let notes = own.clone();
    let mut memory = Memory::load(&notes);
    let started = Instant::now();
    // The web view keeps its own files beside the agent's, not beside the program.
    let mut context = WebContext::new(Some(own.join("window")));
    let state = move || {
        // The agent somebody runs by hand, and otherwise the service.
        let now = SystemTime::now();
        let by_hand = read_status(&own, now);
        match (&service, by_hand) {
            (Some(service), Status::Idle) => {
                let status = read_status(service, now);
                if status == Status::Idle && read_journal(service).is_none() {
                    return (status, read_journal(&own), own.clone());
                }
                // The journal of the service also while it does not run, unless only one by hand
                // has one.
                (status, read_journal(service), service.clone())
            }
            _ => (by_hand, read_journal(&own), own.clone()),
        }
    };
    let language = sys_locale::get_locale().unwrap_or_default();
    let texts = Texts::for_language(&language);

    let events = EventLoopBuilder::<Signal>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let events = without_dock_entry(events);
    let proxy = events.create_proxy();
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |event| {
        // Fails only when the loop has ended.
        let _ = menu_proxy.send_event(Signal::Menu(event));
    }));
    let tray_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray_proxy.send_event(Signal::Tray(event));
    }));
    let size = size(&events);
    // Looked up once: nobody installs WebView2 while the icon runs and gets the menu back.
    let windowed = Window::available();
    if !windowed {
        eprintln!("hangar-backup-tray: no web view on this system, the window is not offered");
    }
    let mut shown: Option<Shown> = None;
    let mut window: Option<Window> = None;
    let mut wishes = Wishes::default();
    events.run(move |event, target, flow| {
        // Held as long as the icon is there.
        let _ = &only_one;
        *flow = ControlFlow::WaitUntil(Instant::now() + LOOK_EVERY);
        let mut open = false;
        let mut look = false;
        match event {
            Event::NewEvents(StartCause::Init | StartCause::ResumeTimeReached { .. }) => {
                look = true;
            }
            Event::UserEvent(Signal::Menu(chosen)) if pause_wish(&chosen.id.0).is_some() => {
                if let Some(pause) = pause_wish(&chosen.id.0) {
                    let (_, _, agent) = state();
                    ask_pause(&proxy, agent, pause);
                }
            }
            Event::UserEvent(Signal::Pause(pause)) => {
                wishes.note = None;
                let (_, _, agent) = state();
                ask_pause(&proxy, agent, pause);
            }
            Event::UserEvent(Signal::PauseAnswered(answer)) => {
                if answer != Some(Asked::Done) {
                    // Without the window there is nowhere else to say it.
                    match (&window, &shown) {
                        (Some(_), _) => wishes.note = Some((0, "notePauseFailed")),
                        (None, Some(icon)) => {
                            if let Err(error) = desktop::notify(&icon.tray, APP, texts.pause_failed)
                            {
                                eprintln!("hangar-backup-tray: {error}");
                            }
                        }
                        (None, None) => {}
                    }
                }
                look = true;
            }
            Event::UserEvent(Signal::Menu(chosen)) => match &shown {
                Some(icon) if chosen.id == *icon.quit.id() => {
                    // Takes the icon away now and not when the mouse next passes over it.
                    window = None;
                    shown = None;
                    *flow = ControlFlow::Exit;
                    return;
                }
                Some(icon) if icon.open.as_ref().map(MenuItem::id) == Some(&chosen.id) => {
                    open = true
                }
                _ => {}
            },
            Event::UserEvent(Signal::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            })) => open = windowed,
            Event::UserEvent(Signal::Close) => window = None,
            Event::UserEvent(Signal::Start(job)) => {
                if wishes.add(job, Instant::now()) {
                    // The agent whose jobs the window shows.
                    let (_, _, agent) = state();
                    ask(&proxy, agent, job);
                }
                look = true;
            }
            Event::UserEvent(Signal::Answered(job, answer)) => {
                wishes.answered(job, answer, Instant::now());
                look = true;
            }
            Event::UserEvent(Signal::Ready) => {
                if let Some(window) = &mut window {
                    window.ready();
                }
                look = true;
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested | WindowEvent::Destroyed,
                window_id,
                ..
            } if window
                .as_ref()
                .is_some_and(|window| window.id() == window_id) =>
            {
                // Gone with all it holds; the next click builds it anew.
                window = None;
            }
            _ => {}
        }
        if open {
            match &window {
                Some(window) => window.focus(),
                None => {
                    // What went wrong the last time is no news any more.
                    wishes.note = None;
                    match Window::open(target, proxy.clone(), &mut context, window_icon()) {
                        Ok(new) => window = Some(new),
                        // Without a web view, as on a Windows without WebView2: the icon goes on.
                        Err(error) => eprintln!("hangar-backup-tray: {error:#}"),
                    }
                }
            }
        }
        if look {
            let (status, journal, agent) = state();
            wishes.look(journal.as_ref(), Instant::now());
            let now = SystemTime::now();
            let alive = agent_alive(&agent, now);
            let installed = service_dir.as_ref() == Some(&agent);
            let outage = watch.look(alive, installed, journal.as_ref(), now);
            let held = journal.as_ref().and_then(|journal| journal.held);
            let paused = journal
                .as_ref()
                .is_some_and(|journal| journal.pause.is_some());
            let text = texts.line(status, held, paused, outage);
            // A green dot would say the opposite of the line.
            let lamp = match (outage, status) {
                (Some(_), Status::Saved) => Status::Missing,
                _ => status,
            };
            let offered = offer(status, journal.as_ref());
            let bars = paused && shows_pause(lamp);
            let drawn = match &mut shown {
                Some(shown) => shown.change(lamp, bars, offered, text, texts, size),
                None => Shown::new(lamp, text, texts, size, windowed).and_then(|mut new| {
                    let changed = new.change(lamp, bars, offered, text, texts, size);
                    shown = Some(new);
                    changed
                }),
            };
            if let (Some(shown), Some(journal)) = (&shown, &journal) {
                let over = alive && journal.link == Link::Answers;
                // One notice at a time: a second one would take the place of the first.
                let told = remind_outage(shown, outage, over, texts, &mut memory, &notes);
                if !told && reminder::may_speak(status) && started.elapsed() >= CATCH_UP {
                    remind(shown, journal, texts, &mut memory, &notes);
                }
            }
            // Windows without its taskbar, for one: tried again with the next look.
            if let Err(error) = drawn {
                eprintln!("hangar-backup-tray: {error:#}");
            }
            if let Some(window) = &window {
                let told = window.show(
                    &language,
                    lamp,
                    text,
                    journal.as_ref(),
                    &wishes.jobs(),
                    wishes.note,
                );
                if let Err(error) = told {
                    eprintln!("hangar-backup-tray: {error:#}");
                }
            }
        }
    })
}

/// Tells of a server or an agent that is gone, if that is due. Whether a notice was shown.
fn remind_outage(
    shown: &Shown,
    outage: Option<Outage>,
    over: bool,
    texts: &Texts,
    memory: &mut Memory,
    dir: &Path,
) -> bool {
    let now = reminder::seconds(SystemTime::now());
    let done = reminder::remind_outage(outage, over, now, memory, |outage| {
        desktop::notify(&shown.tray, APP, texts.remind_outage(outage))
    });
    match done {
        Ok(told) => {
            if told.changed {
                keep(memory, dir);
            }
            told.shown
        }
        Err(error) => {
            eprintln!("hangar-backup-tray: {error}");
            false
        }
    }
}

fn keep(memory: &Memory, dir: &Path) {
    if let Err(error) = memory.save(dir) {
        eprintln!("hangar-backup-tray: the reminder cannot be noted: {error}");
    }
}

/// Shows the reminder that is due, if any, and notes that it was, once it could be shown.
fn remind(shown: &Shown, journal: &Journal, texts: &Texts, memory: &mut Memory, dir: &Path) {
    let now = reminder::seconds(SystemTime::now());
    let changed = reminder::remind(journal, now, memory, |due| {
        let lines = [
            (&due.failed, texts.remind_failed),
            (&due.overdue, texts.remind_overdue),
        ];
        let text: Vec<String> = lines
            .into_iter()
            .filter(|(jobs, _)| !jobs.is_empty())
            .map(|(jobs, line)| line.replace("{jobs}", &jobs.join(", ")))
            .collect();
        desktop::notify(&shown.tray, APP, &text.join("\n"))
    });
    match changed {
        Ok(true) => keep(memory, dir),
        Ok(false) => {}
        Err(error) => eprintln!("hangar-backup-tray: {error}"),
    }
}

/// The logo in the title of the window.
fn window_icon() -> Option<tao::window::Icon> {
    let (size, pixels) = IDLE.last()?;
    tao::window::Icon::from_rgba(pixels.to_vec(), *size, *size).ok()
}

#[cfg(target_os = "macos")]
fn without_dock_entry(mut events: EventLoop<Signal>) -> EventLoop<Signal> {
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS as _};
    events.set_activation_policy(ActivationPolicy::Accessory);
    events
}

struct Shown {
    status: Status,
    /// The icon shows the pause in place of the state.
    paused: bool,
    offer: Offer,
    /// What the menu and the tooltip say about it.
    text: &'static str,
    tray: TrayIcon,
    line: MenuItem,
    /// `None` where there is no window to open.
    open: Option<MenuItem>,
    quit: MenuItem,
}

impl Shown {
    fn new(
        status: Status,
        text: &'static str,
        texts: &Texts,
        size: u32,
        windowed: bool,
    ) -> anyhow::Result<Self> {
        let line = MenuItem::new(text, false, None);
        // Only what works is offered: without a web view there is no window to show.
        let open = windowed.then(|| MenuItem::new(texts.open, true, None));
        let quit = MenuItem::new(texts.quit, true, None);
        let menu = menu(&line, open.as_ref(), &quit, Offer::Nothing, texts)?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // The left button opens the window, the right one the menu.
            .with_menu_on_left_click(false)
            .with_icon(icon(status, false, size)?)
            .with_tooltip(tooltip(text))
            .build()?;
        Ok(Self {
            status,
            paused: false,
            offer: Offer::Nothing,
            text,
            tray,
            line,
            open,
            quit,
        })
    }

    fn change(
        &mut self,
        status: Status,
        paused: bool,
        offered: Offer,
        text: &'static str,
        texts: &Texts,
        size: u32,
    ) -> anyhow::Result<()> {
        if offered != self.offer {
            let menu = menu(&self.line, self.open.as_ref(), &self.quit, offered, texts)?;
            self.tray.set_menu(Some(Box::new(menu)));
            self.offer = offered;
        }
        if (status, paused, text) == (self.status, self.paused, self.text) {
            return Ok(());
        }
        self.tray.set_icon(Some(icon(status, paused, size)?))?;
        // The color is never the only sign.
        self.tray.set_tooltip(Some(tooltip(text)))?;
        self.line.set_text(text);
        (self.status, self.paused, self.text) = (status, paused, text);
        Ok(())
    }
}

fn menu(
    line: &MenuItem,
    open: Option<&MenuItem>,
    quit: &MenuItem,
    offered: Offer,
    texts: &Texts,
) -> anyhow::Result<Menu> {
    let menu = Menu::new();
    menu.append(line)?;
    if let Some(open) = open {
        menu.append(open)?;
    }
    match offered {
        Offer::Nothing => {}
        Offer::Resume => menu.append(&MenuItem::with_id("resume", texts.resume, true, None))?,
        Offer::Pause => {
            let hour = MenuItem::with_id("pause:hour", texts.pause_hour, true, None);
            let morning = MenuItem::with_id("pause:morning", texts.pause_morning, true, None);
            let until = MenuItem::with_id("pause:open", texts.pause_open, true, None);
            let pause = Submenu::with_items(texts.pause, true, &[&hour, &morning, &until])?;
            menu.append(&pause)?;
        }
    }
    menu.append_items(&[&PredefinedMenuItem::separator(), quit])?;
    Ok(menu)
}

fn tooltip(text: &str) -> String {
    format!("{APP}: {text}")
}

/// `None` when another icon holds it.
fn lock(dir: &Path) -> anyhow::Result<Option<fs::File>> {
    let file = fs::File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("tray.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Pixels of the icon on the main screen.
fn size(events: &EventLoop<Signal>) -> u32 {
    let scale = events
        .primary_monitor()
        .map_or(1.0, |monitor| monitor.scale_factor());
    (16.0 * scale).round() as u32
}

fn icon(status: Status, paused: bool, size: u32) -> anyhow::Result<Icon> {
    let icons = match status {
        _ if paused => PAUSED,
        Status::Idle => IDLE,
        Status::Saved => SAVED,
        Status::Missing => MISSING,
        Status::Failed => FAILED,
        Status::Running => RUNNING,
    };
    // The first that is large enough; the system makes it smaller.
    let fits = icons.iter().find(|(drawn, _)| *drawn >= size);
    let (size, pixels) = fits.or(icons.last()).context("there are no icons")?;
    Ok(Icon::from_rgba(pixels.to_vec(), *size, *size)?)
}

#[cfg(test)]
mod tests {
    use hangar_backup_agent::JobLine;

    use super::*;

    #[test]
    fn a_wish_stays_until_it_shows_or_comes_to_nothing() {
        let now = Instant::now();
        let mut wishes = Wishes::default();
        assert!(wishes.add(1, now));
        assert!(!wishes.add(1, now), "asked for already");
        assert!(wishes.add(2, now));
        wishes.look(None, now);
        assert_eq!(wishes.jobs(), [1, 2]);
        wishes.answered(1, Some(Asked::Queued), now);
        wishes.answered(2, None, now);
        assert_eq!(wishes.jobs(), [1]);
        assert_eq!(wishes.note, Some((2, "noteFailed")));
        let mut journal = Journal {
            jobs: vec![JobLine {
                id: 1,
                name: "Test".into(),
                active: true,
                last: None,
                running: false,
                waiting: false,
                good: None,
                since: 0,
                overdue_after: None,
            }],
            ..Journal::default()
        };
        wishes.look(Some(&journal), now);
        assert_eq!(wishes.jobs(), [1]);
        journal.jobs[0].waiting = true;
        wishes.look(Some(&journal), now);
        assert!(wishes.jobs().is_empty());
        // One that was over between two looks.
        wishes.add(1, now);
        assert_eq!(wishes.note, None);
        wishes.answered(1, Some(Asked::Queued), now);
        wishes.look(None, now + SHOWS_WITHIN);
        assert!(wishes.jobs().is_empty());
        assert_eq!(wishes.note, None);
        // An agent that never says anything.
        wishes.add(1, now);
        wishes.look(None, now + SHOWS_WITHIN);
        assert!(wishes.jobs().is_empty());
        assert_eq!(wishes.note, Some((1, "noteFailed")));
        for (answer, note) in [
            (Asked::Busy, None),
            (Asked::Soon, Some("noteSoon")),
            (Asked::HooksSoon, Some("noteHooksSoon")),
            (Asked::Unknown, Some("noteUnknown")),
        ] {
            wishes.add(1, now);
            wishes.answered(1, Some(answer), now);
            assert_eq!(
                (wishes.jobs(), wishes.note),
                (vec![], note.map(|note| (1, note)))
            );
        }
    }

    #[test]
    fn a_pause_is_offered_only_where_the_agent_takes_it() {
        let mut journal = Journal::default();
        assert_eq!(offer(Status::Saved, None), Offer::Nothing);
        assert_eq!(offer(Status::Saved, Some(&journal)), Offer::Nothing);
        journal.can_pause = true;
        assert_eq!(offer(Status::Saved, Some(&journal)), Offer::Pause);
        assert_eq!(offer(Status::Idle, Some(&journal)), Offer::Nothing);
        journal.pause = Some(hangar_backup_agent::Paused { until: None });
        assert_eq!(offer(Status::Failed, Some(&journal)), Offer::Resume);
        for word in ["pause:hour", "pause:morning", "pause:open", "resume"] {
            assert!(pause_wish(word).is_some(), "{word}");
        }
        assert_eq!(pause_wish("start:1"), None);
    }

    #[test]
    fn every_state_has_an_icon_of_its_own_in_every_size() {
        let all = [IDLE, SAVED, MISSING, FAILED, RUNNING, PAUSED];
        for (index, icons) in all.iter().enumerate() {
            for (size, pixels) in *icons {
                assert_eq!(pixels.len(), (size * size * 4) as usize);
                // The middle of the dot.
                let middle = size * 200 / 256;
                let at = ((middle * size + middle) * 4) as usize;
                let dot = &pixels[at..at + 4];
                assert_eq!(dot[3], 255);
                for other in &all[..index] {
                    let same = other.iter().find(|(known, _)| known == size).unwrap();
                    assert_ne!(dot, &same.1[at..at + 4]);
                }
            }
        }
        for size in [1, 16, 17, 32, 500] {
            icon(Status::Saved, false, size).unwrap();
            icon(Status::Saved, true, size).unwrap();
        }
    }
}

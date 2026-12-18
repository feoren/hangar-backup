//! The icon itself and the loop that keeps it current.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use hangar_backup_agent::{
    default_dir, platform, read_journal, read_status, system, Status, DIR_VARIABLE,
};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::WebContext;

use crate::texts::Texts;
use crate::window::Window;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

const APP: &str = "Hangar Backup";
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// What the loop hears of besides time and the window.
pub enum Signal {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    /// The page of the window can be shown something.
    Ready,
    /// The page asks to be closed, as with the Escape key.
    Close,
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
    // The web view keeps its own files beside the agent's, not beside the program.
    let mut context = WebContext::new(Some(own.join("window")));
    let state = move || {
        // The agent somebody runs by hand, and otherwise the service.
        let now = SystemTime::now();
        let by_hand = read_status(&own, now);
        match (&service, by_hand) {
            (Some(service), Status::Idle) => {
                let status = read_status(service, now);
                // The journal of the service also while it does not run, unless only one by hand
                // has one.
                let journal = read_journal(service).or_else(|| read_journal(&own));
                (status, journal)
            }
            _ => (by_hand, read_journal(&own)),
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
            Event::UserEvent(Signal::Menu(chosen)) => match &shown {
                Some(icon) if chosen.id == icon.quit => {
                    // Takes the icon away now and not when the mouse next passes over it.
                    window = None;
                    shown = None;
                    *flow = ControlFlow::Exit;
                    return;
                }
                Some(icon) if icon.open.as_ref() == Some(&chosen.id) => open = true,
                _ => {}
            },
            Event::UserEvent(Signal::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            })) => open = windowed,
            Event::UserEvent(Signal::Close) => window = None,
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
                None => match Window::open(target, proxy.clone(), &mut context, window_icon()) {
                    Ok(new) => window = Some(new),
                    // Without a web view, as on a Windows without WebView2: the icon goes on.
                    Err(error) => eprintln!("hangar-backup-tray: {error:#}"),
                },
            }
        }
        if look {
            let (status, journal) = state();
            let drawn = match &mut shown {
                Some(shown) => shown.change(status, texts, size),
                None => Shown::new(status, texts, size, windowed).map(|new| shown = Some(new)),
            };
            // Windows without its taskbar, for one: tried again with the next look.
            if let Err(error) = drawn {
                eprintln!("hangar-backup-tray: {error:#}");
            }
            if let Some(window) = &window {
                let told = window.show(&language, status, texts.of(status), journal.as_ref());
                if let Err(error) = told {
                    eprintln!("hangar-backup-tray: {error:#}");
                }
            }
        }
    })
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
    tray: TrayIcon,
    line: MenuItem,
    /// `None` where there is no window to open.
    open: Option<MenuId>,
    quit: MenuId,
}

impl Shown {
    fn new(status: Status, texts: &Texts, size: u32, windowed: bool) -> anyhow::Result<Self> {
        let line = MenuItem::new(texts.of(status), false, None);
        // Only what works is offered: without a web view there is no window to show.
        let open = windowed.then(|| MenuItem::new(texts.open, true, None));
        let quit = MenuItem::new(texts.quit, true, None);
        let menu = Menu::new();
        let separator = PredefinedMenuItem::separator();
        menu.append(&line)?;
        if let Some(open) = &open {
            menu.append(open)?;
        }
        menu.append_items(&[&separator, &quit])?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // The left button opens the window, the right one the menu.
            .with_menu_on_left_click(false)
            .with_icon(icon(status, size)?)
            .with_tooltip(tooltip(status, texts))
            .build()?;
        Ok(Self {
            status,
            tray,
            line,
            open: open.map(|open| open.id().clone()),
            quit: quit.id().clone(),
        })
    }

    fn change(&mut self, status: Status, texts: &Texts, size: u32) -> anyhow::Result<()> {
        if status == self.status {
            return Ok(());
        }
        self.tray.set_icon(Some(icon(status, size)?))?;
        // The color is never the only sign.
        self.tray.set_tooltip(Some(tooltip(status, texts)))?;
        self.line.set_text(texts.of(status));
        self.status = status;
        Ok(())
    }
}

fn tooltip(status: Status, texts: &Texts) -> String {
    format!("{APP}: {}", texts.of(status))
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

fn icon(status: Status, size: u32) -> anyhow::Result<Icon> {
    let icons = match status {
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
    use super::*;

    #[test]
    fn every_state_has_an_icon_of_its_own_in_every_size() {
        let all = [IDLE, SAVED, MISSING, FAILED, RUNNING];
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
            icon(Status::Saved, size).unwrap();
        }
    }
}

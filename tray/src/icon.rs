//! The icon itself and the loop that keeps it current.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use hangar_backup_agent::{default_dir, platform, read_status, system, Status, DIR_VARIABLE};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::texts::Texts;

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

const APP: &str = "Hangar Backup";
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Shows the icon until somebody closes it. Returns at once when there is one already.
pub fn show() -> anyhow::Result<()> {
    let own = default_dir(platform(), &|name| std::env::var_os(name))
        .with_context(|| format!("no folder for the agent's data; set {DIR_VARIABLE}"))?;
    fs::create_dir_all(&own)?;
    let Some(only_one) = lock(&own)? else {
        return Ok(());
    };
    let service = system::Layout::system().map(|layout| layout.status).ok();
    let status = move || {
        // The agent somebody runs by hand, and otherwise the service.
        let now = SystemTime::now();
        let by_hand = read_status(&own, now);
        match (&service, by_hand) {
            (Some(service), Status::Idle) => read_status(service, now),
            _ => by_hand,
        }
    };
    let language = sys_locale::get_locale().unwrap_or_default();
    let texts = Texts::for_language(&language);

    let events = EventLoopBuilder::<MenuEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let events = without_dock_entry(events);
    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        // Fails only when the loop has ended.
        let _ = proxy.send_event(event);
    }));
    let size = size(&events);
    let mut shown: Option<Shown> = None;
    events.run(move |event, _, flow| {
        // Held as long as the icon is there.
        let _ = &only_one;
        *flow = ControlFlow::WaitUntil(Instant::now() + LOOK_EVERY);
        match event {
            Event::NewEvents(StartCause::Init | StartCause::ResumeTimeReached { .. }) => {
                let status = status();
                let drawn = match &mut shown {
                    Some(shown) => shown.change(status, texts, size),
                    None => Shown::new(status, texts, size).map(|new| shown = Some(new)),
                };
                // Windows without its taskbar, for one: tried again with the next look.
                if let Err(error) = drawn {
                    eprintln!("hangar-backup-tray: {error:#}");
                }
            }
            Event::UserEvent(chosen)
                if shown.as_ref().is_some_and(|shown| chosen.id == shown.quit) =>
            {
                // Takes the icon away now and not when the mouse next passes over it.
                shown = None;
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    })
}

#[cfg(target_os = "macos")]
fn without_dock_entry(mut events: EventLoop<MenuEvent>) -> EventLoop<MenuEvent> {
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS as _};
    events.set_activation_policy(ActivationPolicy::Accessory);
    events
}

struct Shown {
    status: Status,
    tray: TrayIcon,
    line: MenuItem,
    quit: tray_icon::menu::MenuId,
}

impl Shown {
    fn new(status: Status, texts: &Texts, size: u32) -> anyhow::Result<Self> {
        let line = MenuItem::new(texts.of(status), false, None);
        let quit = MenuItem::new(texts.quit, true, None);
        let menu = Menu::new();
        menu.append_items(&[&line, &PredefinedMenuItem::separator(), &quit])?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon(status, size)?)
            .with_tooltip(tooltip(status, texts))
            .build()?;
        Ok(Self {
            status,
            tray,
            line,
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
fn size(events: &EventLoop<MenuEvent>) -> u32 {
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

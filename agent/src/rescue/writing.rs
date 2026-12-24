//! One restore: the pages and chunks of the image come from the server, [`crate::disks::write`]
//! puts them on the disk. While it waits for either, the console stays alive: it says when the
//! server is gone and takes the wish to cancel.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::{ChunkId, ChunkRef};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use super::screen::{Key, Line, List, Screen, Term};
use super::texts::{fill, T};
use crate::api::{Api, ApiError};
use crate::control::{Control, Halt};
use crate::disks::write::{Pages, Phase, Step};
use crate::fetch::FetchError;

/// Chunks on the way or waiting to be written, of 1 MiB each.
const AHEAD: usize = 8;
const TICK: Duration = Duration::from_millis(100);
/// The speed is that of the last so long.
const SPEED_OVER: Duration = Duration::from_secs(20);
const MIB: u64 = 1024 * 1024;

/// What the console shows while a disk is written.
pub struct Progress<'t> {
    term: &'t mut dyn Term,
    language: usize,
    disk: String,
    /// The size of the image.
    bytes: u64,
    /// Set once the person wants to cancel.
    cancelled: bool,
    step: Option<Step>,
    drawn: Option<Instant>,
    /// When which block was reached, in the current phase.
    seen: VecDeque<(Instant, u64)>,
    gone: bool,
    /// How long without an answer until the server counts as gone.
    patience: Duration,
}

impl<'t> Progress<'t> {
    pub fn new(
        term: &'t mut dyn Term,
        language: usize,
        disk: String,
        bytes: u64,
        patience: Duration,
    ) -> Self {
        Self {
            term,
            language,
            disk,
            bytes,
            cancelled: false,
            step: None,
            drawn: None,
            seen: VecDeque::new(),
            gone: false,
            patience,
        }
    }

    fn screen(&self) -> Screen {
        let t = |text: T| text.of(self.language);
        let title = match self.step.map(|step| step.phase) {
            None => t(T::Preparing),
            Some(Phase::Writing) => t(T::Writing),
            Some(Phase::Checking) => t(T::Checking),
        };
        let mut screen = Screen::new(title).say(self.disk.clone()).say("");
        if let Some(step) = self.step {
            let done = step.block.min(step.blocks);
            let percent = done * 100 / step.blocks.max(1);
            let filled = usize::try_from(percent / 2).unwrap_or(0).min(50);
            screen = screen.say(format!(
                "[{}{}] {percent} %",
                "█".repeat(filled),
                "░".repeat(50 - filled)
            ));
            let mut line = format!(
                "{} / {}",
                size((done * MIB).min(self.bytes)),
                size(self.bytes)
            );
            if let Some(speed) = self.speed().filter(|speed| *speed > 0) {
                let left = (step.blocks - done) / speed;
                line = format!(
                    "{line}   {speed} MB/s   {}",
                    fill(t(T::Remaining), &[&duration(left)])
                );
            }
            screen = screen.say(line);
        }
        if self.gone {
            screen = screen.say("").warn(t(T::ServerGone));
        }
        screen.keys = t(T::LeaveItOn).to_owned();
        screen
    }

    /// Blocks, of 1 MiB, a second.
    fn speed(&self) -> Option<u64> {
        let (first, last) = (self.seen.front()?, self.seen.back()?);
        let millis = u64::try_from(last.0.duration_since(first.0).as_millis()).ok()?;
        (millis > 2000).then(|| last.1.saturating_sub(first.1) * 1000 / millis)
    }

    fn show(&mut self, now: bool) {
        if now
            || self
                .drawn
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
        {
            self.drawn = Some(Instant::now());
            let screen = self.screen();
            self.term.draw(&screen);
        }
    }

    /// Asks before cancelling.
    fn ask_to_cancel(&mut self) {
        let t = |text: T| text.of(self.language);
        let mut chosen = 0;
        loop {
            let mut screen = Screen::new(t(T::Writing)).warn(t(T::AbortAsk));
            screen.below.push(Line::plain(self.disk.clone()));
            screen.list = Some(List {
                items: vec![(t(T::AbortNo).into(), true), (t(T::AbortYes).into(), true)],
                chosen,
            });
            screen.keys = t(T::KeysList).to_owned();
            self.term.draw(&screen);
            match self.term.key(None) {
                Some(Key::Up) => chosen = 0,
                Some(Key::Down) => chosen = 1,
                Some(Key::Enter) => break,
                Some(Key::Escape) => {
                    chosen = 0;
                    break;
                }
                _ => {}
            }
        }
        self.cancelled = chosen == 1;
        self.show(true);
    }

    /// Takes what was typed meanwhile.
    fn keys(&mut self) -> Result<(), ApiError> {
        while !self.cancelled {
            match self.term.key(Some(Duration::ZERO)) {
                Some(Key::Escape) => self.ask_to_cancel(),
                Some(_) => {}
                None => return Ok(()),
            }
        }
        Err(ApiError::Halted(Halt::Cancelled))
    }

    /// Before every block.
    pub fn step(&mut self, step: Step) -> Result<(), ApiError> {
        let turned = self.step.is_none_or(|last| last.phase != step.phase);
        if turned {
            self.seen.clear();
        }
        self.step = Some(step);
        let now = Instant::now();
        let apart = Duration::from_millis(500);
        if self
            .seen
            .back()
            .is_none_or(|(at, _)| now.duration_since(*at) >= apart)
        {
            self.seen.push_back((now, step.block));
            while self
                .seen
                .front()
                .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_OVER)
            {
                self.seen.pop_front();
            }
        }
        self.show(turned);
        self.keys()
    }

    /// Waits for an answer of the server.
    fn wait<R: Send + 'static>(
        &mut self,
        handle: &Handle,
        task: &mut JoinHandle<Result<R, ApiError>>,
    ) -> Result<R, ApiError> {
        let begun = Instant::now();
        loop {
            let answer = handle.block_on(async { tokio::time::timeout(TICK, &mut *task).await });
            if let Ok(answer) = answer {
                if self.gone {
                    self.gone = false;
                    self.seen.clear();
                    self.show(true);
                }
                return answer.map_err(|_| ApiError::Network("a download task failed".into()))?;
            }
            if !self.gone && begun.elapsed() >= self.patience {
                self.gone = true;
                self.show(true);
            }
            if let Err(error) = self.keys() {
                task.abort();
                return Err(error);
            }
        }
    }
}

type Asked = JoinHandle<Result<Bytes, ApiError>>;

/// The image of one snapshot on the server.
pub struct Downloads<'p, 't> {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    snapshot: i64,
    ui: &'p RefCell<Progress<'t>>,
    /// The page the chunks are asked of.
    page: Option<u32>,
    refs: Vec<ChunkRef>,
    /// Asked for, from chunk `first` on.
    waiting: VecDeque<Asked>,
    first: usize,
}

impl<'p, 't> Downloads<'p, 't> {
    /// `api` is to go on trying for as long as it takes: the person decides when to give up.
    pub fn new(api: Api, handle: Handle, snapshot: i64, ui: &'p RefCell<Progress<'t>>) -> Self {
        Self {
            api,
            control: Control::idle(),
            handle,
            snapshot,
            ui,
            page: None,
            refs: Vec::new(),
            waiting: VecDeque::new(),
            first: 0,
        }
    }

    fn drop_waiting(&mut self) {
        for task in self.waiting.drain(..) {
            task.abort();
        }
    }

    fn ask(&self, page: u32, id: ChunkId) -> Asked {
        let (api, control) = (self.api.clone(), self.control.clone());
        let snapshot = self.snapshot;
        self.handle
            .spawn(async move { api.restore_chunk(snapshot, page, id, &control).await })
    }
}

impl Pages for Downloads<'_, '_> {
    fn page(&mut self, number: u32) -> Result<ImagePage, FetchError> {
        let (api, control) = (self.api.clone(), self.control.clone());
        let snapshot = self.snapshot;
        let mut task = self
            .handle
            .spawn(async move { api.restore_image_page(snapshot, number, &control).await });
        Ok(self.ui.borrow_mut().wait(&self.handle, &mut task)?)
    }

    fn chunk(&mut self, page: &ImagePage, index: usize) -> Result<Bytes, FetchError> {
        if self.page != Some(page.page) || index != self.first {
            self.drop_waiting();
            self.page = Some(page.page);
            self.refs = page.chunk_refs();
            self.first = index;
        }
        while self.waiting.len() < AHEAD && self.first + self.waiting.len() < self.refs.len() {
            let next = self.refs[self.first + self.waiting.len()];
            self.waiting.push_back(self.ask(page.page, next.id));
        }
        let wanted = self.refs.get(index).copied();
        let (Some(wanted), Some(mut task)) = (wanted, self.waiting.pop_front()) else {
            return Err(FetchError::Damaged);
        };
        self.first += 1;
        let bytes = self.ui.borrow_mut().wait(&self.handle, &mut task)?;
        // Whatever happened on the way: only the content that was backed up is written.
        if bytes.len() != wanted.len as usize || ChunkId::of(&bytes) != wanted.id {
            return Err(FetchError::Damaged);
        }
        Ok(bytes)
    }
}

impl Drop for Downloads<'_, '_> {
    fn drop(&mut self) {
        self.drop_waiting();
    }
}

/// As the makers of disks count: 1 GB is a thousand million bytes.
pub fn size(bytes: u64) -> String {
    let (unit, name) = match bytes {
        1_000_000_000_000.. => (1_000_000_000_000, "TB"),
        1_000_000_000.. => (1_000_000_000, "GB"),
        _ => (1_000_000, "MB"),
    };
    format!("{}.{} {name}", bytes / unit, bytes % unit * 10 / unit)
}

/// `1:05:09` or `4:07`.
fn duration(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

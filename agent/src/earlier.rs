//! What a run may take over unread: the files earlier runs have listed. The lists have the order of
//! the walk, so both go through them side by side, a page at a time.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use hangar_backup_protocol::agent::EntryPageResponse;
use hangar_backup_protocol::{compare_paths, Entry};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::walk::Stopped;

/// A file list, page by page.
pub trait Pages: Send {
    /// `None` after the last page. A page may be empty.
    fn next(&mut self) -> Result<Option<Vec<Entry>>, Stopped>;
}

struct List {
    pages: Box<dyn Pages>,
    entries: VecDeque<Entry>,
}

impl List {
    /// Goes forward to `path`.
    fn find(&mut self, path: &str) -> Result<Option<Entry>, Stopped> {
        loop {
            while let Some(entry) = self.entries.front() {
                let order = compare_paths(&entry.path, path);
                if order.is_gt() {
                    return Ok(None);
                }
                let passed = self.entries.pop_front();
                if order.is_eq() {
                    return Ok(passed);
                }
            }
            match self.pages.next()? {
                Some(entries) => self.entries = entries.into(),
                None => return Ok(None),
            }
        }
    }
}

/// The lists a run builds upon. Empty for one that reads everything.
#[derive(Default)]
pub struct Earlier {
    lists: Vec<List>,
}

impl Earlier {
    pub fn add(&mut self, pages: Box<dyn Pages>) {
        self.lists.push(List {
            pages,
            entries: VecDeque::new(),
        });
    }

    /// The file an earlier run listed at `path` that is the `same` as the one there now. Paths are
    /// asked for in the order of `compare_paths`, each one once.
    pub fn find(
        &mut self,
        path: &str,
        same: impl Fn(&Entry) -> bool,
    ) -> Result<Option<Entry>, Stopped> {
        for list in &mut self.lists {
            if let Some(entry) = list.find(path)?.filter(&same) {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }
}

/// Why the server's pages ended early. The thread that reads the files only knows that it is over.
#[derive(Clone, Default)]
pub struct Failure(Arc<Mutex<Option<ApiError>>>);

impl Failure {
    fn set(&self, error: ApiError) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
    }

    pub fn take(&self) -> Option<ApiError> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The list of an earlier run on the server. Asks for the next page while one is worked on.
pub struct Remote {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    run: i64,
    earlier: i64,
    failure: Failure,
    /// The page that was asked for.
    asked: Option<(u32, JoinHandle<Result<EntryPageResponse, ApiError>>)>,
}

impl Remote {
    pub fn new(
        api: Api,
        control: Arc<Control>,
        handle: Handle,
        run: i64,
        earlier: i64,
        failure: Failure,
    ) -> Self {
        let mut remote = Self {
            api,
            control,
            handle,
            run,
            earlier,
            failure,
            asked: None,
        };
        remote.ask(0);
        remote
    }

    fn ask(&mut self, page: u32) {
        let (api, control) = (self.api.clone(), self.control.clone());
        let (run, earlier) = (self.run, self.earlier);
        let answer = async move { api.earlier_files(run, earlier, page, &control).await };
        self.asked = Some((page, self.handle.spawn(answer)));
    }
}

impl Pages for Remote {
    fn next(&mut self) -> Result<Option<Vec<Entry>>, Stopped> {
        let Some((page, asked)) = self.asked.take() else {
            return Ok(None);
        };
        let answer = self
            .handle
            .block_on(asked)
            .unwrap_or_else(|_| Err(ApiError::Network("a download task failed".into())));
        match answer {
            Ok(answer) => {
                // Only ever forwards, whatever the answer says.
                if let Some(next) = answer.next_page.filter(|next| *next > page) {
                    self.ask(next);
                }
                Ok(Some(answer.entries))
            }
            Err(error) => {
                self.failure.set(error);
                Err(Stopped)
            }
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Some((_, asked)) = &self.asked {
            asked.abort();
        }
    }
}

/// Pages that are there already, for tests.
#[cfg(test)]
pub struct Local(pub VecDeque<Vec<Entry>>);

#[cfg(test)]
impl Pages for Local {
    fn next(&mut self) -> Result<Option<Vec<Entry>>, Stopped> {
        Ok(self.0.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_backup_protocol::EntryKind;

    fn entry(path: &str, modified_ns: i64) -> Entry {
        Entry {
            path: path.into(),
            kind: EntryKind::File {
                size: 0,
                chunks: Vec::new(),
            },
            modified_ns,
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        }
    }

    fn earlier(lists: &[&[&[(&str, i64)]]]) -> Earlier {
        let mut earlier = Earlier::default();
        for list in lists {
            let pages = list
                .iter()
                .map(|page| page.iter().map(|(path, time)| entry(path, *time)).collect());
            earlier.add(Box::new(Local(pages.collect())));
        }
        earlier
    }

    #[test]
    fn a_file_is_found_across_pages_and_gaps() {
        let mut list = earlier(&[&[&[("/a/b", 1), ("/a/c", 1)], &[], &[("/a b", 1), ("/d", 1)]]]);
        let mut found = |path| list.find(path, |_| true).unwrap().map(|entry| entry.path);
        assert_eq!(found("/a/a"), None);
        assert_eq!(found("/a/b").as_deref(), Some("/a/b"));
        assert_eq!(found("/a/bb"), None);
        assert_eq!(found("/a b").as_deref(), Some("/a b"));
        assert_eq!(found("/c"), None);
        assert_eq!(found("/d").as_deref(), Some("/d"));
        assert_eq!(found("/e"), None);
    }

    #[test]
    fn the_second_list_helps_where_the_first_has_nothing_that_fits() {
        let mut lists = earlier(&[
            &[&[("/a", 1), ("/b", 1)]],
            &[&[("/a", 2), ("/b", 2), ("/c", 2)]],
        ]);
        let mut found = |path, time| {
            let same = |entry: &Entry| entry.modified_ns == time;
            lists.find(path, same).unwrap().is_some()
        };
        assert!(found("/a", 1));
        assert!(found("/b", 2));
        assert!(found("/c", 2));
    }
}

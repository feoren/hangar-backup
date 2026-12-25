//! Room for what people take out of the server at once: so much altogether, a part of it that
//! members never get, and so much for each of them. One member can neither fill the memory nor
//! keep the others out.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Bytes;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::person::Person;

pub struct Room {
    all: Arc<Semaphore>,
    /// What the members may have together. The rest is the admin's.
    members: Arc<Semaphore>,
    each: usize,
    /// Of the members that have some right now.
    own: Mutex<HashMap<i64, Arc<Semaphore>>>,
}

/// Goes back when it is dropped.
#[derive(Debug)]
pub struct Place {
    permits: Vec<OwnedSemaphorePermit>,
}

impl Place {
    /// Both go back together.
    pub fn and(mut self, other: Self) -> Self {
        self.permits.extend(other.permits);
        self
    }
}

impl Room {
    /// `each`: for one member, at most `members`, which is at most `all`.
    pub fn new(all: usize, members: usize, each: usize) -> Self {
        Self {
            all: Arc::new(Semaphore::new(all)),
            members: Arc::new(Semaphore::new(members)),
            each,
            own: Mutex::default(),
        }
    }

    /// The most that one person can ever get.
    pub fn most(&self) -> usize {
        self.each
    }

    /// What nobody has right now.
    pub fn free(&self) -> usize {
        self.all.available_permits()
    }

    /// Where a place for this person comes from, their own first: whoever has too much already waits
    /// in front of nobody else.
    fn sources(&self, person: Person) -> Vec<Arc<Semaphore>> {
        let mut sources = Vec::with_capacity(3);
        if let Person::Member(id) = person {
            let mut own = self.own.lock().unwrap_or_else(PoisonError::into_inner);
            // A permit holds its semaphore, so these are the ones nobody has anything of.
            own.retain(|_, own| Arc::strong_count(own) > 1);
            let own = own
                .entry(id)
                .or_insert_with(|| Arc::new(Semaphore::new(self.each)));
            sources.push(own.clone());
            sources.push(self.members.clone());
        }
        sources.push(self.all.clone());
        sources
    }

    /// `None` when there is not enough. `units` is at most [`Room::most`].
    pub fn try_take(&self, person: Person, units: u32) -> Option<Place> {
        let sources = self.sources(person).into_iter();
        let permits = sources.map(|source| source.try_acquire_many_owned(units).ok());
        Some(Place {
            permits: permits.collect::<Option<_>>()?,
        })
    }

    /// Waits for it, `None` once `patience` is over.
    pub async fn take(&self, person: Person, units: u32, patience: Duration) -> Option<Place> {
        let wait = async {
            let mut permits = Vec::with_capacity(3);
            for source in self.sources(person) {
                permits.push(source.acquire_many_owned(units).await.ok()?);
            }
            Some(Place { permits })
        };
        tokio::time::timeout(patience, wait).await.ok().flatten()
    }

    /// Whether [`Room::try_take`] would give it right now.
    pub fn has(&self, person: Person, units: u32) -> bool {
        self.sources(person)
            .iter()
            .all(|source| source.available_permits() >= units as usize)
    }
}

/// The bytes and their place in one: the place goes once the last piece of them is gone. Takes no
/// more memory than they have, whatever the vector still has room for.
pub fn bytes_with<P: Send + 'static>(bytes: Vec<u8>, place: P) -> Bytes {
    struct Owner<P>(Box<[u8]>, #[allow(dead_code)] P);
    impl<P> AsRef<[u8]> for Owner<P> {
        fn as_ref(&self) -> &[u8] {
            &self.0
        }
    }
    Bytes::from_owner(Owner(bytes.into_boxed_slice(), place))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANNA: Person = Person::Member(1);
    const BEN: Person = Person::Member(2);
    const CLEO: Person = Person::Member(3);

    #[test]
    fn a_member_has_a_share_and_the_admin_always_has_some() {
        let room = Room::new(10, 8, 4);
        let anna = room.try_take(ANNA, 4).unwrap();
        assert!(room.try_take(ANNA, 1).is_none());
        assert!(!room.has(ANNA, 1) && room.has(BEN, 4));
        let _ben = room.try_take(BEN, 4).unwrap();
        assert!(room.try_take(CLEO, 1).is_none(), "the rest is the admin's");
        let admin = room.try_take(Person::Admin, 2).unwrap();
        assert!(room.try_take(Person::Admin, 1).is_none());
        drop((anna, admin));
        assert_eq!(room.free(), 6);
        assert!(room.try_take(CLEO, 4).is_some());
    }

    #[test]
    fn what_was_refused_takes_nothing() {
        let room = Room::new(4, 3, 3);
        let _some = room.try_take(ANNA, 2).unwrap();
        assert!(room.try_take(BEN, 2).is_none());
        assert_eq!(room.free(), 2);
        assert!(room.try_take(BEN, 1).is_some());
        assert!(room.own.lock().unwrap().len() <= 2);
    }

    #[tokio::test]
    async fn a_short_wait_is_no_refusal() {
        let room = Room::new(4, 3, 3);
        let first = room.try_take(ANNA, 3).unwrap();
        let short = Duration::from_millis(20);
        assert!(room.take(ANNA, 1, short).await.is_none());
        let (second, ()) = tokio::join!(room.take(ANNA, 1, Duration::from_secs(20)), async {
            tokio::time::sleep(short).await;
            drop(first);
        });
        assert!(second.is_some());
    }
}

//! Very many names at once, in as little memory as they take.

/// Short names of objects, each once: 16 bytes for one and some room, where a hash table takes two or
/// three times that and far more while it grows.
#[derive(Default)]
pub struct ShortNames(Vec<u128>);

impl ShortNames {
    pub fn add(&mut self, name: u128) {
        let names = &mut self.0;
        if names.len() == names.capacity() {
            // The backups of a job name mostly the same: often that is all it takes.
            tidy(names);
            if names.len() > names.capacity() / 4 * 3 {
                names.reserve_exact((names.len() / 2).max(1024));
            }
        }
        names.push(name);
    }

    pub fn finish(mut self) -> SortedNames {
        tidy(&mut self.0);
        SortedNames(self.0)
    }
}

fn tidy(names: &mut Vec<u128>) {
    names.sort_unstable();
    names.dedup();
}

/// The same when no more of them come, so one is found by halving.
#[derive(Default)]
pub struct SortedNames(Vec<u128>);

impl SortedNames {
    pub fn contains(&self, name: u128) -> bool {
        self.0.binary_search(&name).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_holds_each_name_once_and_little_more_than_that() {
        let mut names = ShortNames::default();
        // What ten backups name that share everything, in an order of its own.
        for _ in 0..10 {
            for number in 0..100_000_u128 {
                names.add(number.wrapping_mul(0x9E37_79B9_7F4A_7C15) << 1);
            }
        }
        assert!(names.0.capacity() < 200_000, "{}", names.0.capacity());
        let names = names.finish();
        assert_eq!(names.0.len(), 100_000);
        for number in 0..100_000_u128 {
            let name = number.wrapping_mul(0x9E37_79B9_7F4A_7C15) << 1;
            assert!(names.contains(name) && !names.contains(name | 1));
        }
        assert!(!SortedNames::default().contains(0));
    }
}

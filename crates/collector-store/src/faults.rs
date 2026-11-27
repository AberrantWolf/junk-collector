//! Named failure points for tests of permanent deletion.
//!
//! Each step of a deletion that touches the disk or the database calls
//! [`point`] first. In normal builds that does nothing. In this crate's tests
//! a test can arm a point (by name and by which time it is reached) so the
//! step fails with an error, or panics to stand in for a crash, and can
//! record the order in which points are reached. Arming is per thread, so
//! tests running side by side don't affect each other.
use super::*;

#[cfg(test)]
pub(crate) use armed::*;

/// Called before a step; fails or panics only when a test armed it.
pub(crate) fn point(name: &'static str) -> Result<()> {
    #[cfg(test)]
    {
        armed::hit(name)?;
    }
    #[cfg(not(test))]
    let _ = name;
    Ok(())
}

#[cfg(test)]
mod armed {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Mode {
        /// The step returns an error.
        Fail,
        /// The step panics, as if the server stopped there.
        Crash,
    }

    #[derive(Default)]
    struct Armed {
        /// (point, which time it is reached, counting from 1, mode)
        faults: Vec<(&'static str, u32, Mode)>,
        reached: Vec<&'static str>,
    }

    thread_local! {
        static ARMED: RefCell<Armed> = RefCell::new(Armed::default());
    }

    pub(crate) fn hit(name: &'static str) -> Result<()> {
        ARMED.with(|armed| {
            let mut armed = armed.borrow_mut();
            armed.reached.push(name);
            let times = armed.reached.iter().filter(|seen| **seen == name).count() as u32;
            let fault = armed
                .faults
                .iter()
                .find(|(point, nth, _)| *point == name && *nth == times)
                .map(|(_, _, mode)| *mode);
            match fault {
                Some(Mode::Fail) => Err(Error::Storage(format!("injected failure at {name}"))),
                Some(Mode::Crash) => {
                    drop(armed);
                    panic!("injected crash at {name}")
                }
                None => Ok(()),
            }
        })
    }

    /// Arm these faults and forget what was reached so far.
    pub(crate) fn arm(faults: &[(&'static str, u32, Mode)]) {
        ARMED.with(|armed| {
            *armed.borrow_mut() = Armed {
                faults: faults.to_vec(),
                reached: vec![],
            }
        });
    }

    /// Disarm, and return the points reached since arming, in order.
    pub(crate) fn disarm() -> Vec<&'static str> {
        ARMED.with(|armed| std::mem::take(&mut *armed.borrow_mut()).reached)
    }

    /// Each point in `reached`, numbered by how many times it was reached so
    /// far: every step a run took, as something a test can arm.
    pub(crate) fn steps(reached: &[&'static str]) -> Vec<(&'static str, u32)> {
        let mut counts = BTreeMap::<&str, u32>::new();
        reached
            .iter()
            .map(|name| {
                let count = counts.entry(name).or_default();
                *count += 1;
                (*name, *count)
            })
            .collect()
    }

    use std::collections::BTreeMap;
}

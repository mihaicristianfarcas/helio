//! What macOS lets the host do (Screen Recording, Accessibility), heard as
//! it changes rather than asked on a timer. A thread of its own keeps one
//! `/api/grants/next` waiting, which the host answers when macOS changes a
//! grant (`helio-host/src/mac/permissions.rs` follows tccd's notification),
//! and hands each answer to the worker, which shows it.
//!
//! When the host goes (it restarts to have Screen Recording; hosting turns
//! off) the request fails, and the thread sleeps until the worker says a
//! host answers again: the worker learns that from the status it reads
//! anyway, so nothing here looks on a timer of its own. A host older than
//! this app has no such answer (404): the rows show what its status says
//! until it moves onto this app's helper (`Snapshot::shown_grants`).
//! Elsewhere there is nothing to grant, and no thread.

use crossbeam_channel::{Receiver, Sender};

use super::api::{Api, Grants};
use super::worker::Cmd;

/// Start listening, on a Mac. The worker says on the sender each time a
/// host answers (the first, or one that started again); dropping it ends
/// the thread.
pub fn spawn(worker: Sender<Cmd>) -> Option<Sender<()>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    // One is enough: a host that answered twice before the thread looked is
    // one reason to ask it.
    let (answering, host_answers) = crossbeam_channel::bounded(1);
    std::thread::Builder::new()
        .name("host-grants".into())
        .spawn(move || listen(host_answers, worker))
        .expect("spawning the grants listener");
    Some(answering)
}

fn listen(host_answers: Receiver<()>, worker: Sender<Cmd>) {
    let mut shown: Option<Grants> = None;
    while host_answers.recv().is_ok() {
        // The host's token is new each time it starts.
        let api = Api::discover();
        loop {
            match api.next_grants(shown) {
                Ok(now) => {
                    shown = Some(now);
                    if worker.send(Cmd::Grants(now)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    tracing::debug!(error = %e, "the host's grants: waiting for it to answer again");
                    break;
                }
            }
        }
    }
}

/// Whether to tell the listener that a host answers: one does now
/// (`answering`, by when it started), and it is not `told`, the one the
/// listener heard of last (None: none, or none answered since).
pub fn newly_answering(told: Option<u64>, answering: Option<u64>) -> bool {
    answering.is_some() && answering != told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listener_hears_of_each_host_once() {
        // The first host to answer.
        assert!(newly_answering(None, Some(100)));
        // The same host, a second later.
        assert!(!newly_answering(Some(100), Some(100)));
        // It restarted: another start time.
        assert!(newly_answering(Some(100), Some(160)));
        // No host answers: nothing to tell.
        assert!(!newly_answering(Some(100), None));
        // Back after a moment without one, even if the same.
        assert!(newly_answering(None, Some(100)));
    }
}

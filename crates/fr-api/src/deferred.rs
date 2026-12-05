//! Work an answered request leaves to run after its response: the TypeScript's
//! `c.executionCtx.waitUntil(promise)` (Workers) or a promise left running (Node).
//!
//! The router has no execution context, so a handler cannot call `waitUntil` itself. It puts the
//! work in its response instead ([`Deferred::attach`], a response extension), and each adapter
//! drains it with [`take_deferred`] once the router answered: `ctx.wait_until` on the Worker,
//! `tokio::spawn` in the self-hosted binary. In-process tests drain and await it the same way
//! (the TypeScript tests call `flushStoreForwards()`).
//!
//! A job is `Send + 'static`: it owns everything it needs (a database URL, an `Arc` transport) and
//! opens its own connection, so it outlives the request that queued it.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};

use axum::response::Response;

/// One piece of background work.
pub type DeferredJob = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// The jobs a handler queued, shared by its clones (a response extension is `Clone`).
#[derive(Clone, Default)]
pub struct Deferred(Arc<Mutex<Vec<DeferredJob>>>);

impl Deferred {
    /// Queues one job.
    pub(crate) fn push(&self, job: impl Future<Output = ()> + Send + 'static) {
        self.jobs().push(Box::pin(job));
    }

    /// Moves the queued jobs into the response, appending to any it already carries. Nothing is
    /// attached when no job was queued.
    pub(crate) fn attach(&self, response: &mut Response) {
        let jobs = std::mem::take(&mut *self.jobs());
        if jobs.is_empty() {
            return;
        }
        match response.extensions().get::<Deferred>() {
            Some(existing) => existing.jobs().extend(jobs),
            None => {
                response
                    .extensions_mut()
                    .insert(Deferred(Arc::new(Mutex::new(jobs))));
            }
        }
    }

    fn jobs(&self) -> MutexGuard<'_, Vec<DeferredJob>> {
        // A job never runs under the lock, so a poisoned lock still holds a consistent list.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl std::fmt::Debug for Deferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deferred")
            .field("jobs", &self.jobs().len())
            .finish()
    }
}

/// Takes the background work out of an answered response. The adapter runs each job after the
/// response (`ctx.wait_until` on the Worker, `tokio::spawn` natively); a test awaits them.
pub fn take_deferred(response: &mut Response) -> Vec<DeferredJob> {
    response
        .extensions_mut()
        .remove::<Deferred>()
        .map(|deferred| std::mem::take(&mut *deferred.jobs()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn queued_jobs_travel_in_the_response_and_run_once_taken() {
        let ran = Arc::new(AtomicUsize::new(0));
        let mut response = Response::new(axum::body::Body::empty());
        assert!(take_deferred(&mut response).is_empty());

        let first = Deferred::default();
        let counter = ran.clone();
        first.push(async move {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        first.attach(&mut response);
        // A second handler layer appends to the jobs already attached.
        let second = Deferred::default();
        let counter = ran.clone();
        second.push(async move {
            counter.fetch_add(10, Ordering::SeqCst);
        });
        second.attach(&mut response);
        // Nothing queued: nothing attached, the existing jobs stay.
        Deferred::default().attach(&mut response);

        let jobs = take_deferred(&mut response);
        assert_eq!(jobs.len(), 2);
        assert!(take_deferred(&mut response).is_empty());
        assert_eq!(
            ran.load(Ordering::SeqCst),
            0,
            "nothing runs before it is awaited"
        );
        for job in jobs {
            job.await;
        }
        assert_eq!(ran.load(Ordering::SeqCst), 11);
    }
}

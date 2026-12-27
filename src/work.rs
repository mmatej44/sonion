//! Work that takes time runs on a small async runtime, away from the interface.
//!
//! The interface holds on to a [`Load`] and looks at it every frame. Letting go of one
//! cancels the work behind it, so leaving a page also stops its requests.

use std::{future::Future, sync::Arc, time::Duration};

use anyhow::Result;
use eframe::egui;
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::oneshot,
    task::AbortHandle,
};

use crate::{
    addon::{Client, client::Problem},
    torrent::Engine,
};

/// A value that is on its way.
pub struct Task<T> {
    receiver: oneshot::Receiver<T>,
    abort: AbortHandle,
}

impl<T> Task<T> {
    /// The value, once it arrived.
    pub fn check(&mut self) -> Option<T> {
        self.receiver.try_recv().ok()
    }

    /// Stays until the work is done.
    pub async fn wait(mut self) {
        let _ = (&mut self.receiver).await;
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.abort.abort();
    }
}

/// Something that was asked for, in whatever state it is.
pub enum Load<T> {
    Waiting(Task<Result<T, Problem>>),
    Ready(T),
    Failed(Problem),
}

impl<T> Load<T> {
    /// Takes the value in once it arrived. True only at that moment.
    pub fn check(&mut self) -> bool {
        let Self::Waiting(task) = self else {
            return false;
        };
        *self = match task.receiver.try_recv() {
            Ok(Ok(value)) => Self::Ready(value),
            Ok(Err(problem)) => Self::Failed(problem),
            Err(oneshot::error::TryRecvError::Empty) => return false,
            // Only a panic gets here, and that has been logged.
            Err(oneshot::error::TryRecvError::Closed) => {
                Self::Failed(Problem("Something went wrong".to_owned()))
            }
        };
        true
    }

    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_waiting(&self) -> bool {
        matches!(self, Self::Waiting(_))
    }
}

/// Starts work and wakes the interface when it is done.
#[derive(Clone)]
pub struct Spawner {
    runtime: Handle,
    ctx: egui::Context,
}

impl Spawner {
    pub fn start<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Task<T> {
        let (sender, receiver) = oneshot::channel();
        let ctx = self.ctx.clone();
        let task = self.runtime.spawn(async move {
            let _ = sender.send(work.await);
            ctx.request_repaint();
        });
        Task {
            receiver,
            abort: task.abort_handle(),
        }
    }

    pub fn load<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, Problem>> + Send + 'static,
    ) -> Load<T> {
        Load::Waiting(self.start(work))
    }

    /// Runs to the end, whoever is still interested.
    pub fn detach(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(work);
    }
}

/// The runtime and what runs on it.
pub struct Work {
    pub engine: Arc<Engine>,
    pub client: Client,
    pub spawner: Spawner,
    runtime: Runtime,
}

impl Work {
    pub fn new(ctx: &egui::Context, engine: Engine) -> Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            // Image decoding and torrent files, which wait for the disk more than they work.
            .max_blocking_threads(16)
            .thread_name("work")
            .enable_all()
            .build()?;
        Ok(Self {
            engine: Arc::new(engine),
            client: Client::new()?,
            spawner: Spawner {
                runtime: runtime.handle().clone(),
                ctx: ctx.clone(),
            },
            runtime,
        })
    }

    /// Waits for something short before the program ends.
    pub fn finish(&self, work: impl Future<Output = ()>) {
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(4), work).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn wait<T>(load: &mut Load<T>) {
        for _ in 0..200 {
            if load.check() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("nothing arrived");
    }

    #[test]
    fn values_arrive_and_dropped_work_stops() {
        let work = Work::new(&egui::Context::default(), Engine::new(PathBuf::new())).expect("work");
        let mut good = work.spawner.load(async { Ok(7) });
        wait(&mut good);
        assert_eq!(good.ready(), Some(&7));
        assert!(!good.check(), "it only arrives once");

        let mut bad: Load<()> = work.spawner.load(async { Err(Problem("no".into())) });
        wait(&mut bad);
        assert!(matches!(bad, Load::Failed(Problem(text)) if text == "no"));

        let (alive, mut watch) = oneshot::channel::<()>();
        let endless = work.spawner.start(async move {
            let _alive = alive;
            std::future::pending::<()>().await;
        });
        std::thread::sleep(Duration::from_millis(20));
        assert!(matches!(
            watch.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        drop(endless);
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(
            watch.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
    }
}

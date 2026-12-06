//! The async reactor: tasks are plain futures, polled once per frame.

use std::{
    cell::RefCell,
    fmt,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use bwapi::Game;

use crate::log::Logger;

/// A running task: how the reactor stores a future.
pub type Task<'game> = Pin<Box<dyn Future<Output = ()> + 'game>>;

/// The tasks of one match. Each is polled once per frame until it completes,
/// then dropped.
pub struct Reactor<'game> {
    tasks: Vec<Task<'game>>,
    /// Tasks spawned while the reactor is ticking, added before the next poll round.
    incoming: Rc<RefCell<Vec<Task<'game>>>>,
    waker: Waker,
}

/// Spawns tasks, also from inside a running task.
#[derive(Clone)]
pub struct Spawner<'game> {
    incoming: Rc<RefCell<Vec<Task<'game>>>>,
}

impl<'game> Spawner<'game> {
    /// Adds a task. It is polled from the next tick on.
    pub fn spawn(&self, task: impl Future<Output = ()> + 'game) {
        self.incoming.borrow_mut().push(Box::pin(task));
    }

    /// Adds a task that ends with `Result`: an `Err` goes to the log as
    /// `{name}: {error}`, `Ok` passes silently.
    pub fn spawn_with_log<E: fmt::Display>(
        &self,
        game: Game<'game>,
        logger: Rc<Logger>,
        name: &'static str,
        task: impl Future<Output = Result<(), E>> + 'game,
    ) {
        self.spawn(async move {
            if let Err(error) = task.await {
                logger.line(game.frame_count(), &format!("{name}: {error}"));
            }
        });
    }
}

/// Nothing to wake: every task is polled again next frame anyway.
struct NoopWake;

impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

impl<'game> Reactor<'game> {
    pub fn new() -> Self {
        Reactor {
            tasks: Vec::new(),
            incoming: Rc::new(RefCell::new(Vec::new())),
            waker: Waker::from(Arc::new(NoopWake)),
        }
    }

    pub fn spawner(&self) -> Spawner<'game> {
        Spawner { incoming: Rc::clone(&self.incoming) }
    }

    /// Adds the spawned tasks, polls every task once, drops the finished ones.
    pub fn tick(&mut self) {
        self.tasks.append(&mut self.incoming.borrow_mut());
        let mut cx = Context::from_waker(&self.waker);
        self.tasks.retain_mut(|task| task.as_mut().poll(&mut cx).is_pending());
    }
}

/// Resolves on the poll after the first one. The reactor polls each task once
/// per frame, so awaiting it yields until the next frame.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// Yields until the next frame.
pub async fn next_frame() {
    YieldNow(false).await
}

/// Yields until the condition holds. Checked once per frame.
pub async fn until<'game>(game: Game<'game>, mut cond: impl FnMut(Game<'game>) -> bool) {
    while !cond(game) {
        next_frame().await;
    }
}

/// Yields for the given number of frames, by the game clock.
pub async fn sleep<'game>(game: Game<'game>, frames: i32) {
    let wake_at = game.frame_count() + frames;
    until(game, move |game| game.frame_count() >= wake_at).await;
}

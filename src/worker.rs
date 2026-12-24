//! Keep socket work independent of the UI executor, even during shutdown.
use async_channel::{Receiver, Sender};
use gpui_kit::{App, AppContext, Context, Subscription, Task};

pub struct Pending {
    _apply: Task<()>,
    _quit: Subscription,
}

impl Pending {
    pub fn start<V: 'static, T: Send + 'static, F: Future<Output = ()> + Send + 'static>(
        cx: &mut Context<V>,
        run: impl FnOnce(Sender<T>) -> F,
        consume: impl FnOnce(Receiver<T>, &mut Context<V>) -> Task<()>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        // Unsubscribing drops the worker on navigation. At application quit
        // GPUI parks the UI executor, so cancel here and drain until EOF.
        let mut worker = Some(cx.background_spawn(run(tx)));
        let drain = rx.clone();
        let quit = App::on_app_quit(cx, move |_| {
            worker.take();
            let drain = drain.clone();
            async move { while drain.recv().await.is_ok() {} }
        });
        Self {
            _quit: quit,
            _apply: consume(rx, cx),
        }
    }
}

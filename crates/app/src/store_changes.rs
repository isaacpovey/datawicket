use datawicket_store::{Area, Store, StoreError};
use gpui::{Context, Task};
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};

use crate::{
    alert::{self, Afterwards},
    bridge::Bridge,
    error::AppError,
};

/// Parts of what is saved, and how to load them again after a change to one.
pub struct SavedPart<L> {
    pub areas: &'static [Area],
    pub load: L,
    pub failed: fn(StoreError) -> AppError,
}

/// Gives an entity what is saved after every change to it, for as long as the task is kept.
pub fn follow<E, T, L, W>(
    saved: SavedPart<L>,
    replace: fn(&mut E, T, &mut Context<E>),
    (store, bridge, cx): (&Store, &Bridge, &Context<E>),
) -> Task<()>
where
    E: 'static,
    T: Send + 'static,
    L: Fn() -> W + Send + 'static,
    W: Future<Output = Result<T, StoreError>> + Send + 'static,
{
    let SavedPart {
        areas,
        load,
        failed,
    } = saved;
    let changes = store.changes();
    let mut loaded = bridge.stream(|sender| async move {
        send_changes((changes, areas), load, sender).await;
    });
    cx.spawn(async move |entity, cx| {
        loop {
            let error = match loaded.next().await {
                Ok(Some(Ok(loaded))) => match entity.update(cx, |it, cx| replace(it, loaded, cx)) {
                    Ok(()) => continue,
                    Err(_) => return,
                },
                Ok(None) => return,
                Ok(Some(Err(error))) => failed(error),
                Err(panic) => AppError::BackgroundWork(panic),
            };
            cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
        }
    })
}

async fn send_changes<T, W>(
    (mut changes, areas): (broadcast::Receiver<Area>, &[Area]),
    load: impl Fn() -> W,
    sender: mpsc::Sender<Result<T, StoreError>>,
) where
    W: Future<Output = Result<T, StoreError>>,
{
    loop {
        match changes.recv().await {
            Ok(changed) if areas.contains(&changed) => {}
            Err(RecvError::Lagged(_)) => {}
            Ok(_) => continue,
            Err(RecvError::Closed) => return,
        }
        if sender.send(load().await).await.is_err() {
            return;
        }
    }
}

use super::*;
use crate::{
    media::video::{self, Decoded},
    worker::Pending,
};
use std::{path::PathBuf, sync::Arc, time::Instant};

/// A single inline player. Keep the frame timer and image changes inside
/// its own view so we don't remeasure the chat on every frame.
pub(in crate::inbox) struct Video {
    pub(super) chat: String,
    pub(super) item: Item,
    pub(super) view: Entity<Player>,
}

impl Video {
    pub(super) fn new(
        path: PathBuf,
        chat: String,
        item: Item,
        cached: Option<Arc<Vec<u8>>>,
        cx: &mut Context<Inbox>,
    ) -> Self {
        let owner = cx.weak_entity();
        let data_id = chat.clone();
        let id = item.message;
        let view = cx.new(|cx: &mut Context<Player>| {
            cx.on_release(|player, cx| {
                if let Some(frame) = player.frame.take() {
                    cx.drop_image(frame, None);
                }
            })
            .detach();
            let job = cx.background_executor().spawn(async move {
                match cached {
                    Some(data) => Ok(data),
                    None => crate::rpc::media::download(&path, &data_id, id, false)
                        .await
                        .map(Arc::new),
                }
            });
            let load = cx.spawn(async move |view, cx| {
                let result = job.await;
                let _ = view.update(cx, |player, cx| {
                    match result {
                        Ok(data) => {
                            player.data = Some(data);
                            player.play(cx);
                        }
                        Err(message) => player.error = Some(message),
                    }
                    cx.notify();
                });
            });
            Player {
                owner,
                _load: load,
                data: None,
                frame: None,
                frames: 0,
                decoder: None,
                tick: None,
                error: None,
                sound: false,
                audio: None,
                audio_error: None,
            }
        });
        Self { chat, item, view }
    }
}

struct Decoder {
    _worker: Task<()>,
    frames: async_channel::Receiver<Decoded>,
}

pub(super) struct Player {
    owner: WeakEntity<Inbox>,
    _load: Task<()>,
    data: Option<Arc<Vec<u8>>>,
    frame: Option<Arc<RenderImage>>,
    frames: u64,
    decoder: Option<Decoder>,
    tick: Option<Task<()>>,
    error: Option<&'static str>,
    sound: bool,
    audio: Option<Pending>,
    audio_error: Option<&'static str>,
}

impl Player {
    fn play(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        if self.decoder.is_none() {
            self.audio = None;
            self.frames = 0;
            let (tx, frames) = async_channel::bounded(2);
            let worker = cx.background_executor().spawn(async move {
                if let Err(reason) = video::stream(data, &tx).await {
                    let _ = tx.send(Err(reason)).await;
                }
            });
            self.decoder = Some(Decoder {
                _worker: worker,
                frames,
            });
        }
        let rx = self.decoder.as_ref().unwrap().frames.clone();
        self.tick = Some(cx.spawn(async move |view, cx| {
            let mut start = None;
            let mut count = 0;
            let mut error = None;
            while let Ok(result) = rx.recv().await {
                let frame = match result {
                    Ok(frame) => frame,
                    Err(reason) => {
                        error = Some(reason);
                        break;
                    }
                };
                let start = *start.get_or_insert_with(Instant::now);
                if view
                    .update(cx, |s, cx| {
                        if let Some(old) = s.frame.replace(frame) {
                            cx.drop_image(old, None);
                        }
                        if count == 0 && s.sound {
                            s.start_audio(cx);
                        }
                        s.frames += 1;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                count += 1;
                let delay = video::position(count).saturating_sub(start.elapsed());
                cx.background_executor().timer(delay).await;
            }
            let _ = view.update(cx, |s, cx| {
                // Let the audio sink drain its last buffered samples on normal EOF.
                s.tick = None;
                if error.is_some() {
                    s.audio = None;
                }
                s.decoder = None;
                s.error = error;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn pause(&mut self) {
        self.tick = None;
        self.audio = None;
    }

    fn start_audio(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let from = video::position(self.frames);
        // Keep audio cancellation independent of the UI executor during quit.
        self.audio = Some(Pending::start(
            cx,
            |tx| async move {
                let _ = tx.try_send(video::audio(data, from).await);
            },
            |rx, cx| {
                cx.spawn(async move |view, cx| {
                    if let Ok(result) = rx.recv().await {
                        let _ = view.update(cx, |s, cx| {
                            s.audio_error = result.err();
                            s.audio = None;
                            if s.audio_error.is_some() {
                                s.sound = false;
                            }
                            cx.notify();
                        });
                    }
                })
            },
        ));
    }
}

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playing = self.tick.is_some();
        let seconds = video::position(self.frames).as_secs();
        let mut controls = div().flex().flex_wrap().items_center().gap_1();
        if let Some(reason) = self.error {
            controls = controls.child(reason);
        } else if self.data.is_none() || self.frame.is_none() {
            controls = controls.child("Loading video…");
        } else {
            controls = controls.child(
                Button::new("playback")
                    .ghost()
                    .xsmall()
                    .label(if playing {
                        "Pause"
                    } else if self.decoder.is_some() {
                        "Resume"
                    } else {
                        "Replay"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.tick.is_some() {
                            s.pause();
                            cx.notify();
                        } else {
                            s.play(cx);
                        }
                    })),
            );
            if let Some(err) = self.audio_error {
                controls = controls.child(err);
            } else {
                controls = controls.child(
                    Button::new("sound")
                        .ghost()
                        .xsmall()
                        .label(if self.sound { "Mute" } else { "Unmute" })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.sound = !s.sound;
                            if s.sound && s.tick.is_some() {
                                s.start_audio(cx);
                            } else {
                                s.audio = None;
                            }
                            cx.notify();
                        })),
                );
            }
            controls = controls.child(format!("{}:{:02}", seconds / 60, seconds % 60));
        }
        controls = controls.child(
            Button::new("stop-video")
                .ghost()
                .xsmall()
                .label("Stop")
                .on_click(cx.listener(|s, _, _, cx| {
                    s.pause();
                    s.decoder = None;
                    let _ = s.owner.update(cx, |inbox, cx| {
                        inbox.video = None;
                        inbox.history.remeasure();
                        cx.notify();
                    });
                })),
        );
        div()
            .min_w_0()
            .w(px(480.))
            .max_w_full()
            .child(
                div()
                    .w_full()
                    .h(px(270.))
                    .bg(rgb(0x000000))
                    .rounded_md()
                    .overflow_hidden()
                    .when_some(self.frame.clone(), |v, frame| {
                        v.child(img(frame).size_full().object_fit(ObjectFit::Contain))
                    }),
            )
            .child(controls)
    }
}

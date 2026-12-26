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
            let quit = cx.on_app_quit(|player, _| {
                // macOS can terminate without dropping entities. Leave audio to its
                // own Pending quit handler so GPUI still drains ffplay before exit.
                player.load = None;
                player.paused = true;
                player.tick = None;
                let frames = player.decoder.take().map(|decoder| decoder.frames);
                async move {
                    if let Some(frames) = frames {
                        while frames.recv().await.is_ok() {}
                    }
                }
            });
            let mut player = Player {
                owner,
                source: (path, data_id, id),
                _quit: quit,
                load: None,
                data: None,
                frame: None,
                frames: 0,
                decoder: None,
                tick: None,
                paused: false,
                error: None,
                sound: false,
                audio: None,
                audio_error: None,
            };
            player.start_load(cached, cx);
            player
        });
        Self { chat, item, view }
    }

    pub(in crate::inbox) fn pause(&self, cx: &mut App) {
        self.view.update(cx, |player, cx| {
            player.pause();
            cx.notify();
        });
    }

    pub(in crate::inbox) fn stop(&self, cx: &mut App) {
        self.view.update(cx, |player, cx| {
            player.stop();
            cx.notify();
        });
    }

    #[cfg(test)]
    pub(super) fn is_playing(&self, cx: &App) -> bool {
        self.view.read(cx).tick.is_some()
    }

    #[cfg(test)]
    pub(super) fn is_paused_with_decoder(&self, cx: &App) -> bool {
        let p = self.view.read(cx);
        p.paused && p.tick.is_none() && p.decoder.is_some()
    }

    #[cfg(test)]
    pub(super) fn start_for_test(&self, cx: &mut App) {
        self.view.update(cx, |player, cx| {
            player.data = Some(Arc::new(Vec::new()));
            player.play(cx);
        });
    }
}

struct Decoder {
    _worker: Task<()>,
    frames: async_channel::Receiver<Decoded>,
}

pub(super) struct Player {
    owner: WeakEntity<Inbox>,
    source: (PathBuf, String, u32),
    _quit: Subscription,
    load: Option<Task<()>>,
    data: Option<Arc<Vec<u8>>>,
    frame: Option<Arc<RenderImage>>,
    frames: u64,
    decoder: Option<Decoder>,
    tick: Option<Task<()>>,
    paused: bool,
    error: Option<&'static str>,
    sound: bool,
    audio: Option<Pending>,
    audio_error: Option<&'static str>,
}

impl Player {
    fn start_load(&mut self, cached: Option<Arc<Vec<u8>>>, cx: &mut Context<Self>) {
        self.error = None;
        self.paused = false;
        let (path, chat, id) = self.source.clone();
        let job = cx.background_spawn(async move {
            match cached {
                Some(data) => Ok(data),
                None => crate::rpc::media::download(&path, &chat, id, false)
                    .await
                    .map(Arc::new),
            }
        });
        self.load = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |player, cx| {
                player.load = None;
                match result {
                    Ok(data) => {
                        player.data = Some(data);
                        if !player.paused {
                            player.play(cx);
                        }
                    }
                    Err(message) => player.error = Some(message),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.paused = false;
        self.error = None;
        if self.decoder.is_none() {
            self.audio = None;
            self.audio_error = None;
            self.frames = 0;
            let (tx, frames) = async_channel::bounded(2);
            let worker = cx.background_spawn(async move {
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
            let mut base_time = None;
            let mut base_frame = 0;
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
                let start = *base_time.get_or_insert_with(Instant::now);
                let Ok(muted) = view.update(cx, |s, cx| {
                    if let Some(old) = s.frame.replace(frame) {
                        cx.drop_image(old, None);
                    }
                    if count == 0 && s.sound {
                        s.start_audio(cx);
                    }
                    s.frames += 1;
                    cx.notify();
                    !s.sound
                }) else {
                    return;
                };
                count += 1;
                let target = video::position(count - base_frame);
                let elapsed = start.elapsed();
                if muted && elapsed > target + std::time::Duration::from_millis(250) {
                    // Rebase after a muted stall or sleep instead of fast-forwarding.
                    // When sound is on, catch up so video stays synced with ffplay.
                    base_time = Some(Instant::now());
                    base_frame = count;
                } else if let Some(delay) = target.checked_sub(elapsed) {
                    cx.background_executor().timer(delay).await;
                }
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
        self.paused = true;
        self.tick = None;
        self.audio = None;
    }

    fn stop(&mut self) -> Option<async_channel::Receiver<Decoded>> {
        self.load = None;
        self.pause();
        self.decoder.take().map(|decoder| decoder.frames)
    }

    #[cfg(test)]
    pub(super) fn is_stopped(&self) -> bool {
        self.load.is_none() && self.tick.is_none() && self.decoder.is_none()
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
            controls = controls.child(reason).child(
                Button::new("retry-video")
                    .ghost()
                    .xsmall()
                    .label("Retry")
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.data.is_some() {
                            s.play(cx);
                        } else {
                            s.start_load(None, cx);
                        }
                    })),
            );
        } else if self.data.is_none() || (self.frame.is_none() && !self.paused) {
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
                    } else if self.frame.is_some() {
                        "Replay"
                    } else {
                        "Play"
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
                    s.stop();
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
            .when(self.error.is_none() || self.frame.is_some(), |view| {
                view.child(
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
            })
            .child(controls)
    }
}

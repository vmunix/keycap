use super::*;
use gpui_kit::component::tooltip::Tooltip;
use std::{sync::Arc, time::Duration};

// At 64 x 64 x 4 bytes each, 256 badges fit in 4 MiB of pixel data.
const CAPACITY: usize = 256;
const TTL: Duration = Duration::from_secs(3600);
#[derive(Default)]
pub(super) struct Avatars {
    pending: HashMap<String, Task<()>>,
    cache: HashMap<String, Badge>,
}

struct Badge {
    loaded: Instant,
    picture: Result<Arc<RenderImage>, &'static str>,
}

impl Avatars {
    fn discard(&mut self, name: &str, cx: &mut App) {
        if let Some(Badge {
            picture: Ok(image), ..
        }) = self.cache.remove(name)
        {
            cx.drop_image(image, None);
        }
    }

    fn remember(&mut self, name: String, badge: Badge, cx: &mut App) {
        // A transient refresh failure need not replace a working avatar.
        // An explicit removal is authoritative.
        if let Err(reason) = &badge.picture
            && *reason != crate::media::avatar::NO_PICTURE
            && let Some(old) = self.cache.get_mut(&name)
            && old.picture.is_ok()
        {
            old.loaded = badge.loaded;
            return;
        }
        self.discard(&name, cx);
        if self.cache.len() >= CAPACITY
            && let Some((oldest, _)) = self.cache.iter().min_by_key(|(_, b)| b.loaded)
        {
            self.discard(&oldest.clone(), cx);
        }
        self.cache.insert(name, badge);
    }
}

impl Inbox {
    pub(super) fn sender_badge(
        &self,
        badge: Div,
        username: &str,
        initials: String,
        ink: u32,
        cx: &Context<Self>,
    ) -> AnyElement {
        if !self.has_composer()
            || username == "Keybase"
            || username.is_empty()
            || !username
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return badge.child(initials).into_any_element();
        }
        let name = username.to_ascii_lowercase();
        let enabled = self.settings.avatars.contains(&name);
        let cached = self.avatars.cache.get(&name).filter(|_| enabled);
        let busy = self.avatars.pending.contains_key(&name);
        let hint = match cached.map(|b| &b.picture) {
            Some(Err(reason)) => format!("{reason} · Click to keep initials"),
            _ if busy => "Loading avatar… Click to keep initials".into(),
            _ if enabled => format!("Show initials for {name}"),
            _ => format!("Load and show {name}’s avatar from Keybase"),
        };
        let mut badge = badge
            .id("sender-badge")
            .test_support()
            .cursor_pointer()
            .overflow_hidden()
            .hover(move |s| s.border_1().border_color(rgb(ink)))
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx));
        badge = if let Some(Badge {
            picture: Ok(image), ..
        }) = cached
        {
            badge.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
        } else {
            badge.child(initials)
        };
        if enabled && !busy && cached.is_none_or(|b| b.loaded.elapsed() >= TTL) {
            let this = cx.weak_entity();
            let user = name.clone();
            badge = badge.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        if bounds.intersects(&window.content_mask().bounds) {
                            window.defer(cx, move |_, cx| {
                                let _ = this.update(cx, |s, cx| s.request_avatar(user, cx));
                            });
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        badge
            .on_click(cx.listener(move |s, _, _, cx| s.toggle_avatar(&name, cx)))
            .into_any_element()
    }

    fn toggle_avatar(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.settings.avatars.remove(name) {
            self.avatars.pending.remove(name);
            if self
                .avatars
                .cache
                .get(name)
                .is_some_and(|b| b.picture.is_err())
            {
                self.avatars.cache.remove(name);
            }
        } else {
            self.settings.avatars.insert(name.to_owned());
        }
        self.save_settings(cx);
    }

    fn request_avatar(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(Backend::Live(path)) = &self.backend else {
            return;
        };
        if !self.settings.avatars.contains(&name)
            || self.avatars.pending.contains_key(&name)
            || self.avatars.pending.len() >= 3
            || self
                .avatars
                .cache
                .get(&name)
                .is_some_and(|b| b.loaded.elapsed() < TTL)
        {
            return;
        }
        let job = cx
            .background_executor()
            .spawn(crate::media::avatar::load(path.clone(), name.clone()));
        let key = name.clone();
        let task = cx.spawn(async move |this, cx| {
            let picture = job.await;
            let _ = this.update(cx, |s, cx| {
                s.avatars.pending.remove(&key);
                s.avatars.remember(
                    key,
                    Badge {
                        loaded: Instant::now(),
                        picture,
                    },
                    cx,
                );
                cx.notify();
            });
        });
        self.avatars.pending.insert(name, task);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Badge, Inbox, Instant, RenderImage};
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[gpui_kit::test]
    fn toggling_a_sender_reuses_the_cached_picture(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                chats.truncate(1);
                chats[0].messages.truncate(1);
                let mut s = Inbox::new(chats, window, cx);
                s.backend = Some(crate::backend::Backend::Live("unused".into()));
                s.selected = Some("api".into());
                s.status = super::Status::Ready {
                    thread_offline: false,
                };
                s.history.reset(1);
                let frame = image::Frame::new(image::RgbaImage::new(64, 64));
                s.avatars.remember(
                    "maya".into(),
                    Badge {
                        loaded: Instant::now(),
                        picture: Ok(Arc::new(RenderImage::new(vec![frame]))),
                    },
                    cx,
                );
                s
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(view.read(cx).settings.avatars.is_empty());
            for on in [true, false, true] {
                window.click("sender-badge", cx);
                window.render_frame(cx);
                let s = view.read(cx);
                assert_eq!(s.settings.avatars.contains("maya"), on);
                assert!(!s.settings.avatars.contains("eli"));
                assert!(s.avatars.pending.is_empty());
                assert!(s.avatars.cache["maya"].picture.is_ok());
                let saved = serde_json::to_vec(&s.settings).unwrap();
                let restored: crate::settings::Settings = serde_json::from_slice(&saved).unwrap();
                assert_eq!(restored.avatars, s.settings.avatars);
            }
        })
        .unwrap();
        view.update(cx, |s, cx| {
            let failed = |reason| Badge {
                loaded: Instant::now(),
                picture: Err(reason),
            };
            s.avatars.remember("maya".into(), failed("Offline"), cx);
            assert!(s.avatars.cache["maya"].picture.is_ok());
            s.avatars
                .remember("maya".into(), failed(crate::media::avatar::NO_PICTURE), cx);
            assert!(s.avatars.cache["maya"].picture.is_err());
        });
    }
}

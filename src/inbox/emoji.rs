//! Load custom emoji for the messages on screen.
use super::*;
use crate::{
    actions::{EmojiImage, EmojiSource, Meta},
    chat::Message,
};
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

// At 96 x 96 x 4 bytes each, 512 emoji fit in 18 MiB of pixel data.
const CAPACITY: usize = 512;
const MAX_LOADING: usize = 3;
// A message can name any number of emoji. Leave the rest as text.
const PER_MESSAGE: usize = 64;
const RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct Emojis {
    pub catalog: Vec<crate::actions::CustomEmoji>,
    pub catalog_chat: Option<String>,
    pub complete_on_load: bool,
    catalog_task: Option<Task<()>>,
    visible: HashSet<EmojiImage>,
    pending: HashMap<EmojiImage, Task<()>>,
    cache: HashMap<EmojiImage, Loaded>,
}

struct Loaded {
    at: Instant,
    picture: Option<Arc<RenderImage>>,
}

impl Emojis {
    pub(super) fn reset_catalog(&mut self) {
        self.catalog.clear();
        self.complete_on_load = false;
        self.catalog_chat = None;
        self.catalog_task = None;
    }

    pub(super) fn begin_frame(&mut self) {
        self.visible.clear();
    }

    // Protect cached images first. Loading an image can change line wrapping
    // and reveal another row earlier in paint order.
    fn protect(&mut self, key: &EmojiImage) {
        if self.cache.contains_key(key) || self.pending.contains_key(key) {
            self.visible.insert(key.clone());
        }
    }

    fn admit(&mut self, key: &EmojiImage) -> bool {
        if !self.wants(key) || (self.visible.len() >= CAPACITY && !self.visible.contains(key)) {
            return false;
        }
        self.visible.insert(key.clone());
        true
    }

    pub(super) fn picture(&self, key: &EmojiImage) -> Option<&Arc<RenderImage>> {
        self.cache.get(key)?.picture.as_ref()
    }

    fn wants(&self, key: &EmojiImage) -> bool {
        !self.pending.contains_key(key)
            && self
                .cache
                .get(key)
                .is_none_or(|e| e.picture.is_none() && e.at.elapsed() >= RETRY)
    }

    pub(super) fn remember(
        &mut self,
        key: EmojiImage,
        picture: Option<Arc<RenderImage>>,
        cx: &mut App,
    ) {
        if self.cache.len() >= CAPACITY && !self.cache.contains_key(&key) {
            let Some(oldest) = self
                .cache
                .iter()
                .filter(|(k, _)| !self.visible.contains(*k))
                .min_by_key(|(_, e)| e.at)
                .map(|(key, _)| key.clone())
            else {
                // A download from a previous viewport finished after we scrolled.
                return;
            };
            self.discard(&oldest, cx);
        }
        self.discard(&key, cx);
        let at = Instant::now();
        self.cache.insert(key, Loaded { at, picture });
    }

    fn discard(&mut self, key: &EmojiImage, cx: &mut App) {
        if let Some(image) = self.cache.remove(key).and_then(|e| e.picture) {
            cx.drop_image(image, None);
        }
    }
}

/// What to draw in place of a custom emoji's name.
pub(super) enum Glyph<'a> {
    Picture(&'a EmojiImage, &'a Arc<RenderImage>),
    Text(&'a str),
}

// Keybase stores the original alias target, including bare names such as
// "wave" and optional skin tones such as ":+1::skin-tone-3:".
fn stock_glyph(target: &str) -> Option<&'static str> {
    let target = target.trim_matches(':');
    let (name, tone) = target.split_once("::skin-tone-").unwrap_or((target, "0"));
    let code = format!(":{name}:");
    let glyph = reactions::exact(&code)
        .or_else(|| reactions::exact(&code.replace('-', "_")))?
        .glyph;
    match tone.parse::<usize>().ok()? {
        0 | 1 => Some(glyph),
        n @ 2..=6 => Some(emojis::get(glyph)?.skin_tones()?.nth(n - 1)?.as_str()),
        _ => None,
    }
}

impl Inbox {
    // Fetch on first use in a conversation. Stick to stock choices on an
    // unavailable service, and release the catalog on switch or Refresh.
    pub(super) fn ensure_catalog(
        &mut self,
        chat: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.emojis.catalog_chat.as_deref() == Some(chat)
            || self.selected.as_deref() != Some(chat)
        {
            return;
        }
        let Some(Backend(path)) = self.backend.clone() else {
            return;
        };
        self.emojis.catalog_chat = Some(chat.to_owned());
        self.emojis.catalog.clear();
        let chat = chat.to_owned();
        let fetch = cx.background_spawn(async move { crate::rpc::user_emojis(&path, &chat).await });
        self.emojis.catalog_task = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(items) = fetch.await else { return };
            let _ = this.update_in(cx, |s, w, cx| {
                if items.is_empty() {
                    return;
                }
                s.emojis.catalog = items;
                s.refresh_picker(cx);
                s.refresh_completion(w, cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn custom_icon(
        &self,
        item: &crate::actions::CustomEmoji,
        cx: &Context<Self>,
    ) -> AnyElement {
        let tile = div().size(px(22.)).flex().items_center().justify_center();
        match &item.source {
            EmojiSource::Stock(code) => {
                if let Some(glyph) = stock_glyph(code) {
                    return tile.child(glyph).into_any_element();
                }
            }
            EmojiSource::Image(key) if self.settings.images => {
                if let Some(picture) = self.emojis.picture(key) {
                    return tile
                        .child(
                            img(picture.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element();
                }
                return tile
                    .children(self.image_loader(vec![key.clone()], cx))
                    .text_xs()
                    .child(item.alias.chars().take(2).collect::<String>())
                    .into_any_element();
            }
            _ => {}
        }
        tile.text_xs()
            .child(item.alias.chars().take(2).collect::<String>())
            .into_any_element()
    }

    /// Return None for names Keybase didn't resolve and images not yet loaded.
    pub(super) fn custom_emoji<'a>(&'a self, meta: &'a Meta, alias: &str) -> Option<Glyph<'a>> {
        match meta.emoji(alias)? {
            EmojiSource::Stock(code) => stock_glyph(code).map(Glyph::Text),
            EmojiSource::Image(key) if self.settings.images => {
                Some(Glyph::Picture(key, self.emojis.picture(key)?))
            }
            EmojiSource::Image(_) => None,
        }
    }

    /// An invisible element that loads this message's emoji once it is on screen.
    pub(super) fn emoji_loader(&self, msg: &Message, cx: &Context<Self>) -> Option<Canvas<()>> {
        if !self.settings.images || self.backend.is_none() {
            return None;
        }
        let images: Vec<_> = msg
            .meta
            .emojis
            .iter()
            .take(PER_MESSAGE)
            .filter_map(|e| match &e.source {
                EmojiSource::Image(key) => Some(key.clone()),
                _ => None,
            })
            .collect();
        self.image_loader(images, cx)
    }

    fn image_loader(&self, mut images: Vec<EmojiImage>, cx: &Context<Self>) -> Option<Canvas<()>> {
        (!images.is_empty()).then(|| {
            on_visible(cx, move |s, cx| {
                images.retain(|key| {
                    s.emojis.protect(key);
                    s.emojis.wants(key)
                });
                if !images.is_empty() {
                    // Let every visible row reserve its existing slots first.
                    let this = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = this.update(cx, |s, cx| {
                            for key in images {
                                s.request_emoji(key, cx);
                            }
                        });
                    });
                }
            })
            .absolute()
            .size_full()
        })
    }

    fn request_emoji(&mut self, key: EmojiImage, cx: &mut Context<Self>) {
        let Some(Backend(path)) = &self.backend else {
            return;
        };
        // Each finished load repaints, and the visible rows ask again.
        if !self.settings.images
            || self.emojis.pending.len() >= MAX_LOADING
            || !self.emojis.admit(&key)
        {
            return;
        }
        let job = cx.background_spawn(crate::media::emoji::load(path.clone(), key.clone()));
        let source = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let picture = job.await.ok();
            let _ = this.update(cx, |s, cx| {
                s.emojis.pending.remove(&source);
                if picture.is_some() {
                    // An image can be taller than the name it replaces.
                    s.history.remeasure();
                }
                s.emojis.remember(source, picture, cx);
                cx.notify();
            });
        });
        self.emojis.pending.insert(key, task);
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, CAPACITY, EmojiImage, EmojiSource, Emojis, Inbox, RenderImage};
    use crate::actions::CustomEmoji;
    use gpui_kit::{AppContext, TestAppContext, base::Root, px, size, test::TestWindowExt};

    #[test]
    fn stock_alias_targets_accept_keybase_spellings() {
        use super::stock_glyph;
        assert_eq!(stock_glyph("wave"), Some("👋"));
        assert_eq!(stock_glyph(":waving-hand:"), Some("👋"));
        assert_eq!(stock_glyph(":+1::skin-tone-0:"), Some("👍"));
        assert_eq!(stock_glyph(":+1::skin-tone-3:"), Some("👍🏼"));
        assert_eq!(stock_glyph("unknown-alias-target"), None);
    }

    fn key(message: u32) -> EmojiImage {
        EmojiImage {
            chat: "ab01".into(),
            message,
        }
    }

    fn picture() -> Arc<RenderImage> {
        let frame = image::Frame::new(image::RgbaImage::new(96, 96));
        Arc::new(RenderImage::new(vec![frame]))
    }

    #[gpui_kit::test]
    fn loaded_emoji_replace_names_in_text_and_reactions(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let mut view = None;
        let handle = cx.open_window(size(px(940.), px(620.)), |window, cx| {
            let entity = cx.new(|cx| {
                let mut chats = crate::preview::conversations();
                chats.truncate(1);
                chats[0].messages.truncate(1);
                let msg = &mut chats[0].messages[0];
                msg.body = ":party:".into();
                msg.meta.emojis = vec![CustomEmoji {
                    alias: "party".into(),
                    source: EmojiSource::Image(key(7)),
                }];
                msg.meta.reactions = vec![(":party:".into(), vec!["eli".into()])];
                let mut s = Inbox::new(chats, window, cx);
                s.selected = Some("api".into());
                s.history.reset(1);
                s
            });
            view = Some(entity.clone());
            Root::new(entity, window, cx)
        });
        let view = view.unwrap();
        let height = |cx: &mut TestAppContext| {
            cx.update_window(handle.into(), |_, w, cx| {
                w.render_frame(cx);
                w.find(("part", 0usize)).bounds().size.height
            })
            .unwrap()
        };
        // The preview has no service. The name stays readable.
        let before = height(cx);
        cx.update_window(handle.into(), |_, w, _| {
            assert!(w.try_find("custom-emoji").is_none());
        })
        .unwrap();
        view.update(cx, |s, cx| {
            s.emojis.remember(key(7), Some(picture()), cx);
            s.history.remeasure();
            cx.notify();
        });
        height(cx);
        cx.run_until_parked();
        assert!(height(cx) > before);
        cx.update_window(handle.into(), |_, w, _| {
            assert!(w.find("custom-emoji").visible());
        })
        .unwrap();
        // The image preference covers emoji too.
        view.update(cx, |s, cx| {
            s.settings.images = false;
            s.history.remeasure();
            cx.notify();
        });
        height(cx);
        cx.run_until_parked();
        assert_eq!(height(cx), before);
        cx.update_window(handle.into(), |_, w, _| {
            assert!(w.try_find("custom-emoji").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn crowded_viewport_settles_and_scroll_releases_slots(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut emojis = Emojis::default();
            let end = CAPACITY as u32;
            for id in 0..end {
                emojis.remember(key(id), Some(picture()), cx);
            }
            let paint = |emojis: &mut Emojis, start| {
                emojis.begin_frame();
                for id in start..end + 64 {
                    emojis.protect(&key(id));
                }
                (start..end + 64)
                    .filter(|&id| emojis.admit(&key(id)))
                    .collect::<Vec<_>>()
            };
            assert!(paint(&mut emojis, 0).is_empty());
            // A late completion cannot displace a visible image.
            emojis.remember(key(end + 64), Some(picture()), cx);
            assert!(paint(&mut emojis, 0).is_empty());
            assert_eq!(paint(&mut emojis, 1), [end]);
            emojis.remember(key(end), Some(picture()), cx);
            assert!(emojis.picture(&key(0)).is_none());
            assert!(paint(&mut emojis, 1).is_empty());
            // Reflow reveals the first row again. Keep the loaded images.
            assert!(paint(&mut emojis, 0).is_empty());
        });
    }

    #[gpui_kit::test]
    fn failures_wait_before_retrying_and_the_cache_stays_bounded(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut emojis = Emojis::default();
            assert!(emojis.wants(&key(1)));
            emojis.remember(key(1), None, cx);
            assert!(!emojis.wants(&key(1)));
            assert!(emojis.picture(&key(1)).is_none());
            for id in 2..=CAPACITY as u32 + 1 {
                emojis.remember(key(id), Some(picture()), cx);
            }
            assert_eq!(emojis.cache.len(), CAPACITY);
            assert!(emojis.wants(&key(1)));
            assert!(!emojis.wants(&key(CAPACITY as u32 + 1)));
        });
    }
}

//! A single budget for rendered inline media, including inactive chats.
use super::{Card, Item, Settings, State, Target, auto_link_anywhere, preview::Preview};
use gpui_kit::App;
use std::{
    cell::Cell,
    collections::HashSet,
    time::{Duration, Instant},
};

const CACHE_BYTES: usize = 72 * 1024 * 1024;
const MAX_CARDS: usize = 128;
const TITLE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, PartialEq)]
pub enum CacheKey {
    Link(Preview),
    File(String, Item),
    // Keep explicit one-off requests and playback overrides local to this visit.
    Once(Item),
}

impl CacheKey {
    pub fn new(chat: &str, item: &Item, settings: &Settings, manual: bool) -> Self {
        if !item.auto(Some(chat), settings) || (manual && item.motion() && !settings.autoplay) {
            return Self::Once(item.clone());
        }
        match &item.target {
            Target::Link(link) => Self::Link(link.clone()),
            Target::File(_) => Self::File(chat.to_owned(), item.clone()),
        }
    }

    fn matches(&self, chat: Option<&str>, item: &Item) -> bool {
        match self {
            Self::Link(link) => matches!(&item.target, Target::Link(current) if current == link),
            Self::File(id, key) => Some(id.as_str()) == chat && item == key,
            Self::Once(key) => item == key,
        }
    }
}

struct Entry {
    key: CacheKey,
    state: State,
    bytes: usize,
    loaded: Instant,
    used: Cell<Instant>,
}

#[derive(Default)]
pub struct Media {
    pub chat: Option<String>,
    entries: Vec<Entry>,
    // Visibility belongs to this visit, independent of shared titles and their expiry.
    collapsed: HashSet<Item>,
    github_cli: bool,
    autoplay: bool,
    images: bool,
}

impl Media {
    // Expire titles at a page refresh or navigation boundary. A long-lived
    // open chat must not issue new network requests on a periodic timer.
    pub fn sync(&mut self, selected: &Option<String>, settings: &Settings, cx: &mut App) -> bool {
        let switched = &self.chat != selected;
        let auth_changed = self.github_cli != settings.github_cli;
        let autoplay_changed = self.autoplay != settings.autoplay;
        let images_changed = self.images != settings.images;
        let mut removed = false;
        if switched {
            self.collapsed.clear();
        }
        let selected_id = selected.as_deref();
        self.entries.retain_mut(|entry| {
            let keep = match &entry.key {
                CacheKey::Link(link) => {
                    auto_link_anywhere(link, settings)
                        && !(auth_changed && link.is_github())
                        && entry.loaded.elapsed() < TITLE_TTL
                }
                // An unfinished attachment is only useful in the old chat.
                // Free its slot for visible media. Links can be shared across chats.
                CacheKey::File(_, item) => {
                    settings.images
                        && !(autoplay_changed && item.motion())
                        && !(switched && matches!(entry.state, State::Loading { .. }))
                }
                CacheKey::Once(item) => {
                    !switched
                        && match &item.target {
                            Target::Link(link) => {
                                !item.auto(selected_id, settings)
                                    && !(auth_changed && link.is_github())
                            }
                            Target::File(_) => {
                                !images_changed && !(autoplay_changed && item.motion())
                            }
                        }
                }
            } && !(switched && matches!(entry.state, State::Stopped | State::Failed(_)));
            if !keep {
                removed = true;
                release(entry, cx);
            }
            keep
        });
        self.chat.clone_from(selected);
        self.github_cli = settings.github_cli;
        self.autoplay = settings.autoplay;
        self.images = settings.images;
        removed
    }

    pub fn collapsed(&self, item: &Item) -> bool {
        self.collapsed.contains(item)
    }

    pub fn toggle_preview(&mut self, item: &Item) {
        if !self.collapsed.remove(item) {
            self.collapsed.insert(item.clone());
        }
    }

    pub fn state(&self, item: &Item, settings: &Settings) -> Option<&State> {
        // An explicit Play/Stop or per-channel override can mask a shared entry.
        let entry = self.entries.iter().rev().find(|e| {
            e.key.matches(self.chat.as_deref(), item)
                && (!matches!(e.key, CacheKey::Link(_))
                    || item.auto(self.chat.as_deref(), settings))
        })?;
        entry.used.set(Instant::now());
        Some(&entry.state)
    }

    /// Reuse cached video bytes even when an auto-played preview was stopped.
    pub fn video_bytes(&self, item: &Item) -> Option<std::sync::Arc<Vec<u8>>> {
        self.entries.iter().rev().find_map(|entry| {
            if !entry.key.matches(self.chat.as_deref(), item) {
                return None;
            }
            match &entry.state {
                State::Ready(Card::Video(_, data)) => Some(data.clone()),
                _ => None,
            }
        })
    }

    /// Resume a cached multi-frame GIF without re-downloading when a per-visit
    /// still override was inserted by `stop_motion`.
    pub fn resume_motion(&mut self, item: &Item, cx: &mut App) -> bool {
        let has_animation = self.entries.iter().any(|entry| {
            matches!(&entry.key, CacheKey::File(id, key) if Some(id.as_str()) == self.chat.as_deref() && key == item)
                && matches!(&entry.state, State::Ready(Card::Picture(image)) if image.frame_count() > 1)
        });
        if !has_animation {
            return false;
        }
        if let Some(i) = self
            .entries
            .iter()
            .position(|entry| entry.key == CacheKey::Once(item.clone()))
        {
            release(&mut self.entries.remove(i), cx);
            return true;
        }
        false
    }

    /// Stop motion for an item. Restore an underlying still poster if one is
    /// cached; for an auto-played GIF, show frame 0 without re-downloading;
    /// otherwise record a per-visit Stopped override to pause autoplay.
    /// Returns true if another cached entry was evicted.
    pub fn stop_motion(&mut self, item: &Item, cx: &mut App) -> bool {
        let underlying = self.entries.iter().find_map(|entry| {
            if !matches!(&entry.key, CacheKey::File(id, key) if Some(id.as_str()) == self.chat.as_deref() && key == item) {
                return None;
            }
            match &entry.state {
                State::Ready(Card::Picture(image)) => Some(image.clone()),
                _ => None,
            }
        });
        if let Some(image) = underlying {
            if image.frame_count() == 1 {
                if let Some(i) = self
                    .entries
                    .iter()
                    .position(|entry| entry.key == CacheKey::Once(item.clone()))
                {
                    release(&mut self.entries.remove(i), cx);
                }
                return false;
            }
            if let Some(bytes) = image.as_bytes(0) {
                let size = image.size(0);
                if let Some(buf) = image::RgbaImage::from_raw(
                    size.width.0 as u32,
                    size.height.0 as u32,
                    bytes.to_vec(),
                ) {
                    let still =
                        std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(
                            buf,
                        )]));
                    return self.set(
                        CacheKey::Once(item.clone()),
                        State::Ready(Card::Picture(still)),
                        cx,
                    );
                }
            }
        }
        self.set(CacheKey::Once(item.clone()), State::Stopped, cx)
    }

    pub fn loading(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e.state, State::Loading { .. }))
            .count()
    }

    /// Return true if another row may need remeasurement.
    pub fn set(&mut self, key: CacheKey, state: State, cx: &mut App) -> bool {
        if let Some(i) = self.entries.iter().position(|entry| entry.key == key) {
            release(&mut self.entries.remove(i), cx);
        }
        let bytes = match &state {
            State::Ready(Card::Picture(image) | Card::Video(image, _)) => {
                let encoded = match &state {
                    State::Ready(Card::Video(_, data)) => data.len(),
                    _ => 0,
                };
                encoded
                    + (0..image.frame_count())
                        .filter_map(|i| image.as_bytes(i))
                        .map(<[u8]>::len)
                        .sum::<usize>()
            }
            _ => 0,
        };
        let now = Instant::now();
        self.entries.push(Entry {
            key,
            state,
            bytes,
            loaded: now,
            used: Cell::new(now),
        });
        let mut evicted = false;
        let mut total: usize = self.entries.iter().map(|e| e.bytes).sum();
        while total > CACHE_BYTES || self.entries.len() > MAX_CARDS {
            let bytes_over = total > CACHE_BYTES;
            let Some((index, _)) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    !matches!(e.state, State::Loading { .. }) && (!bytes_over || e.bytes > 0)
                })
                .min_by_key(|(_, e)| e.used.get())
            else {
                break;
            };
            let entry = &mut self.entries[index];
            total -= entry.bytes;
            release(entry, cx);
            evicted = true;
            // A visible auto-loaded picture must not trigger an endless
            // download/evict cycle when the viewport exceeds the budget.
            if !bytes_over
                || matches!(&entry.key, CacheKey::File(id, _) if self.chat.as_ref() != Some(id))
            {
                self.entries.remove(index);
            }
        }
        evicted
    }
}

fn release(entry: &mut Entry, cx: &mut App) {
    entry.bytes = 0;
    if let State::Ready(Card::Picture(image) | Card::Video(image, _)) =
        std::mem::replace(&mut entry.state, State::Stopped)
    {
        cx.drop_image(image, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Message;
    use gpui_kit::{AppContext, RenderImage, TestAppContext};
    use std::sync::Arc;

    fn link(id: u32, body: &str) -> Item {
        Item::for_message(
            &Message {
                id,
                body: body.into(),
                ..Default::default()
            },
            "",
        )
        .remove(0)
    }

    fn poster(id: u32) -> Item {
        Item::for_message(
            &Message {
                id,
                attachment: Some(
                    serde_json::from_value(serde_json::json!({
                        "object": {"mimeType": "image/gif", "size": 2048},
                        "preview": {"mimeType":"image/png", "size":512}
                    }))
                    .unwrap(),
                ),
                ..Default::default()
            },
            "",
        )
        .remove(0)
    }

    fn picture() -> State {
        let frame = image::Frame::new(image::RgbaImage::new(8, 8));
        State::Ready(Card::Picture(Arc::new(RenderImage::new(vec![frame]))))
    }

    fn title() -> State {
        State::Ready(Card::Title("open".into()))
    }

    #[gpui_kit::test]
    fn switching_chats_frees_all_pending_attachment_slots(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let settings = Settings::default();
            cache.sync(&Some("a".into()), &settings, cx);
            for id in 1..=3 {
                let key = CacheKey::new("a", &poster(id), &settings, false);
                let task = cx.background_spawn(std::future::pending());
                cache.set(key, State::Loading { _task: task }, cx);
            }
            assert_eq!(cache.loading(), 3);
            cache.sync(&Some("b".into()), &settings, cx);
            assert_eq!(cache.loading(), 0);
        });
    }

    #[gpui_kit::test]
    fn duplicate_cards_share_one_request_across_chats_until_expiry(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let mut settings = Settings {
                github: true,
                ..Default::default()
            };
            let a = link(1, "https://github.com/acme/dev/pull/7/files");
            let b = link(2, "https://github.com/acme/dev/pull/7#diff");
            let c = link(2, "https://github.com/acme/dev/pull/8");
            let key = CacheKey::new("a", &a, &settings, false);
            cache.sync(&Some("a".into()), &settings, cx);
            let task = cx.background_spawn(async {});
            cache.set(key.clone(), State::Loading { _task: task }, cx);
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(matches!(
                cache.state(&b, &settings),
                Some(State::Loading { .. })
            ));
            assert!(cache.state(&c, &settings).is_none());
            cache.set(key.clone(), title(), cx);
            assert!(matches!(cache.state(&b, &settings), Some(State::Ready(_))));
            // Visiting a chat with github = Some(false) hides the shared card without evicting it.
            settings.update_channel("muted-gh", |ch| ch.github = Some(false));
            cache.sync(&Some("muted-gh".into()), &settings, cx);
            assert!(cache.state(&b, &settings).is_none());
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(matches!(cache.state(&b, &settings), Some(State::Ready(_))));
            cache.toggle_preview(&b);
            assert!(cache.collapsed(&b));
            assert!(!cache.collapsed(&a));
            cache.entries[0].loaded -= TITLE_TTL;
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&b, &settings).is_none());
            assert!(cache.collapsed(&b));
            cache.set(key.clone(), title(), cx);
            assert!(cache.collapsed(&b));
            cache.sync(&Some("a".into()), &settings, cx);
            assert!(!cache.collapsed(&b));
            assert!(matches!(cache.state(&b, &settings), Some(State::Ready(_))));
            settings.github_cli = true;
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&b, &settings).is_none());
            cache.set(key, title(), cx);
            cache.entries[0].loaded -= TITLE_TTL;
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&b, &settings).is_none());
        });
    }

    #[gpui_kit::test]
    fn once_is_per_card_and_disabling_hosts_drops_their_cache(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let mut settings = Settings::default();
            let a = link(1, "https://example.org/news");
            let b = link(2, "https://example.org/news");
            cache.sync(&Some("a".into()), &settings, cx);
            cache.set(CacheKey::new("a", &a, &settings, true), title(), cx);
            assert!(cache.state(&a, &settings).is_some() && cache.state(&b, &settings).is_none());
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&a, &settings).is_none());
            settings.hosts.push("example.org".into());
            cache.sync(&Some("b".into()), &settings, cx);
            cache.set(CacheKey::new("b", &a, &settings, false), title(), cx);
            assert!(cache.state(&b, &settings).is_some());
            settings.hosts.clear();
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&b, &settings).is_none());
        });
    }

    #[gpui_kit::test]
    fn same_message_number_in_another_chat_never_reuses_attachment(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let mut settings = Settings::default();
            let item = poster(1);
            cache.sync(&Some("a".into()), &settings, cx);
            cache.set(CacheKey::new("a", &item, &settings, false), picture(), cx);
            cache.set(
                CacheKey::new("a", &item, &settings, true),
                State::Stopped,
                cx,
            );
            assert!(matches!(
                cache.state(&item, &settings),
                Some(State::Stopped)
            ));
            cache.sync(&Some("b".into()), &settings, cx);
            assert!(cache.state(&item, &settings).is_none());
            cache.sync(&Some("a".into()), &settings, cx);
            assert!(matches!(
                cache.state(&item, &settings),
                Some(State::Ready(_))
            ));
            settings.images = false;
            cache.sync(&Some("a".into()), &settings, cx);
            assert!(cache.state(&item, &settings).is_none());
        });
    }

    #[gpui_kit::test]
    fn evicted_visible_picture_does_not_auto_download_again(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let settings = Settings::default();
            cache.sync(&Some("a".into()), &settings, cx);
            cache.set(
                CacheKey::new("a", &poster(1), &settings, false),
                picture(),
                cx,
            );
            cache.entries[0].bytes = CACHE_BYTES;
            assert!(cache.set(
                CacheKey::new("a", &poster(2), &settings, false),
                picture(),
                cx
            ));
            assert!(matches!(
                cache.state(&poster(1), &settings),
                Some(State::Stopped)
            ));
            assert!(matches!(
                cache.state(&poster(2), &settings),
                Some(State::Ready(_))
            ));
            for i in 0..MAX_CARDS {
                let item = link(i as u32, "https://example.org/news");
                cache.set(CacheKey::Once(item), title(), cx);
            }
            assert_eq!(cache.entries.len(), MAX_CARDS);
        });
    }

    #[gpui_kit::test]
    fn stop_motion_restores_still_poster_and_keeps_cached_video_bytes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut cache = Media::default();
            let settings = Settings::default();
            let gif = poster(1);
            cache.sync(&Some("a".into()), &settings, cx);
            cache.set(CacheKey::new("a", &gif, &settings, false), picture(), cx);
            let animated = State::Ready(Card::Picture(Arc::new(RenderImage::new(vec![
                image::Frame::new(image::RgbaImage::new(8, 8)),
                image::Frame::new(image::RgbaImage::new(8, 8)),
            ]))));
            cache.set(CacheKey::Once(gif.clone()), animated, cx);
            assert!(!cache.stop_motion(&gif, cx));
            assert!(matches!(
                cache.state(&gif, &settings),
                Some(State::Ready(Card::Picture(img))) if img.frame_count() == 1
            ));

            let video_item = Item::for_message(
                &Message {
                    id: 2,
                    attachment: Some(
                        serde_json::from_value(serde_json::json!({
                            "object": {"mimeType": "video/mp4", "size": 2048},
                            "preview": {"mimeType": "image/png", "size": 512}
                        }))
                        .unwrap(),
                    ),
                    ..Default::default()
                },
                "",
            )
            .remove(0);
            let autoplay = Settings {
                autoplay: true,
                ..Default::default()
            };
            let raw = Arc::new(vec![1, 2, 3, 4]);
            let preview = Arc::new(RenderImage::new(vec![
                image::Frame::new(image::RgbaImage::new(8, 8)),
                image::Frame::new(image::RgbaImage::new(8, 8)),
            ]));
            cache.set(
                CacheKey::new("a", &video_item, &autoplay, false),
                State::Ready(Card::Video(preview, raw.clone())),
                cx,
            );
            assert!(!cache.stop_motion(&video_item, cx));
            assert!(matches!(
                cache.state(&video_item, &autoplay),
                Some(State::Stopped)
            ));
            assert_eq!(cache.video_bytes(&video_item), Some(raw));

            // Stopping an auto-played GIF shows frame 0 and Play resumes it without re-downloading.
            let auto_gif = poster(3);
            let animated = State::Ready(Card::Picture(Arc::new(RenderImage::new(vec![
                image::Frame::new(image::RgbaImage::new(8, 8)),
                image::Frame::new(image::RgbaImage::new(8, 8)),
            ]))));
            cache.set(
                CacheKey::new("a", &auto_gif, &autoplay, false),
                animated,
                cx,
            );
            assert!(!cache.stop_motion(&auto_gif, cx));
            assert!(matches!(
                cache.state(&auto_gif, &autoplay),
                Some(State::Ready(Card::Picture(img))) if img.frame_count() == 1
            ));
            assert!(cache.resume_motion(&auto_gif, cx));
            assert!(matches!(
                cache.state(&auto_gif, &autoplay),
                Some(State::Ready(Card::Picture(img))) if img.frame_count() == 2
            ));
        });
    }
}

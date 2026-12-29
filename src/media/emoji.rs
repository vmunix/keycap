//! Custom emoji are ordinary image attachments in a hidden conversation.
use super::{image, on_media_thread, rpc};
use crate::actions::EmojiImage;
use gpui_kit::RenderImage;
use std::{path::PathBuf, sync::Arc};

// Keybase rejects uploads over 256 kB, but a sender names the attachment.
const LIMIT: usize = 1024 * 1024;
// Enough for a large emoji on a 2x display.
const EDGE: u32 = 96;

pub(crate) async fn load(
    path: PathBuf,
    source: EmojiImage,
) -> Result<Arc<RenderImage>, &'static str> {
    let data =
        rpc::media::download_limited(&path, &source.chat, source.message, false, LIMIT).await?;
    on_media_thread(move || image::decode_image(&data, false, (EDGE, EDGE))).await
}

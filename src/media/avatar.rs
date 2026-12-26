use super::{image, on_interactive_thread, on_media_thread, preview, rpc};
use gpui_kit::RenderImage;
use std::{fs::File, io::Read, path::PathBuf, sync::Arc};
use url::Url;

pub(crate) const NO_PICTURE: &str = "No profile picture";
const UNAVAILABLE: &str = "Avatar unavailable";
const LIMIT: u64 = 1024 * 1024;

pub(crate) async fn load(path: PathBuf, name: String) -> Result<Arc<RenderImage>, &'static str> {
    let source = rpc::media::avatar_url(&path, &name)
        .await?
        .ok_or(NO_PICTURE)?;
    let url = Url::parse(&source).map_err(|_| UNAVAILABLE)?;
    let work = move || {
        let mut data = Vec::new();
        let input: Box<dyn Read> = match url.scheme() {
            "file" => Box::new(File::open(cache_path(&url)?).map_err(|_| UNAVAILABLE)?),
            "https"
                if url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none() =>
            {
                let host = url.domain().ok_or(UNAVAILABLE)?;
                let response = preview::http_client(Some(host))?
                    .get(url)
                    .send()
                    .map_err(|_| UNAVAILABLE)?;
                if !response.status().is_success() {
                    return Err(UNAVAILABLE);
                }
                Box::new(response)
            }
            _ => return Err(UNAVAILABLE),
        };
        input
            .take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| UNAVAILABLE)?;
        if data.len() as u64 > LIMIT {
            return Err(UNAVAILABLE);
        }
        image::decode_image(&data, false, (64, 64))
    };
    // Keep remote HTTPS avatar fetches on the background media pool so they
    // cannot block the interactive viewer and composer thumbnail pool.
    if source.starts_with("file:") {
        on_interactive_thread(work).await
    } else {
        on_media_thread(work).await
    }
}

fn cache_path(url: &Url) -> Result<PathBuf, &'static str> {
    let path = url.to_file_path().map_err(|_| UNAVAILABLE)?;
    if path.parent().and_then(|p| p.file_name()) != Some("avatars".as_ref())
        || path.extension() != Some("avatar".as_ref())
        || !path
            .file_name()
            .is_some_and(|n| n.as_encoded_bytes().starts_with(b"avatar"))
    {
        return Err(UNAVAILABLE);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_keybase_avatar_cache_files() {
        let parse = |s| cache_path(&Url::parse(s).unwrap());
        assert_eq!(
            parse("file:///my%20cache/avatars/avatar123.avatar").unwrap(),
            PathBuf::from("/my cache/avatars/avatar123.avatar")
        );
        assert!(parse("file:///avatars/other.png").is_err());
        assert!(parse("file:///temp/avatar123.avatar").is_err());
    }
}

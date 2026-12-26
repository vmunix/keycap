//! The UI only knows chat requests, pages and change hints.
use crate::{
    chat::{Change, Page, Request},
    rpc,
    timing::Sample,
};
use std::{path::PathBuf, time::Instant};

#[derive(Clone)]
pub struct Backend(pub PathBuf);

impl Backend {
    pub async fn mark_read(
        &self,
        id: &str,
        through: u32,
        force_unread: bool,
    ) -> Result<(), &'static str> {
        rpc::mark_read(&self.0, id, through, force_unread).await
    }

    pub async fn listen(self, events: async_channel::Sender<Change>) -> Result<(), &'static str> {
        rpc::listen(&self.0, events).await
    }

    pub async fn request(
        self,
        request: Request,
        mut sample: Option<Sample>,
    ) -> (Result<Page, &'static str>, Option<Sample>) {
        let page = self.request_pages(request, &mut sample).await;
        if let Some(sample) = &mut sample {
            sample.decoded(&page);
        }
        (page, sample)
    }

    // Reconstruct a contiguous window through the saved message. The service
    // paginates before resolving edits and deletes, so row counts are not cursors.
    async fn request_pages(
        &self,
        request: Request,
        sample: &mut Option<Sample>,
    ) -> Result<Page, &'static str> {
        let mut pages = Pages::new(request);
        let mut newer = Vec::new();
        let mut total_events = 0;
        loop {
            let (page, finished) = pages.next(self, sample).await?;
            let Page::Thread(mut part) = page else {
                return Ok(page);
            };
            if part.offline && part.events == 0 && newer.iter().all(Vec::is_empty) {
                return Ok(Page::Thread(part));
            }
            total_events += part.events;
            if finished {
                for mut page in newer.into_iter().rev() {
                    part.messages.append(&mut page);
                }
                part.events = total_events;
                return Ok(Page::Thread(part));
            }
            newer.push(part.messages);
        }
    }
}

// The thread view gathers the whole requested range. Background scans yield
// after each page so one large backlog cannot block other conversations.
pub(crate) struct Pages {
    request: Request,
    newest: u32,
    visited: std::collections::HashSet<Vec<u8>>,
}

impl Pages {
    pub(crate) fn new(request: Request) -> Self {
        Self {
            request,
            newest: 0,
            visited: Default::default(),
        }
    }

    pub(crate) async fn next(
        &mut self,
        backend: &Backend,
        sample: &mut Option<Sample>,
    ) -> Result<(Page, bool), &'static str> {
        let request = &mut self.request;
        let visited = &mut self.visited;
        let start = Instant::now();
        let bytes = rpc::fetch(&backend.0, request).await;
        let elapsed = start.elapsed();
        let decode_start = Instant::now();
        let page = bytes
            .as_deref()
            .map_err(|e| *e)
            .and_then(|data| rpc::decode(request, data));
        if let Some(sample) = sample {
            sample.transport += elapsed;
            sample.decode += decode_start.elapsed();
            sample.bytes += bytes.as_ref().map_or(0, Vec::len);
        }
        let page = page?;
        let Request::Thread(_, q) = request else {
            return Ok((page, true));
        };
        let Page::Thread(mut part) = page else {
            unreachable!()
        };
        if part.offline && part.events == 0 {
            part.newest = self.newest;
            if part.next.is_none() {
                part.next = q.next.clone();
            }
            return Ok((Page::Thread(part), true));
        }
        if let Some(cursor) = &part.next
            && (Some(cursor) == q.next.as_ref() || !visited.insert(cursor.clone()))
        {
            return Err("Keybase returned a repeated history cursor.");
        }
        self.newest = self.newest.max(part.newest);
        part.newest = self.newest;
        let finished = part.next.is_none()
            || part.offline
            || match &q.goal {
                Some(goal) => part.messages.iter().any(|m| goal.reached(m)),
                None => !part.messages.is_empty(),
            };
        if !finished {
            q.next = part.next.take();
            q.count = 160;
        }
        Ok((Page::Thread(part), finished))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Goal, HistoryQuery, ThreadPage};
    use serde::Deserialize;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
    };

    // Exercise the whole page walk, including the opaque cursor on the wire.
    fn walk(pages: &[(u32, u8, bool)]) -> Result<ThreadPage, &'static str> {
        #[derive(Deserialize)]
        struct Args {
            query: serde_json::Value,
            pagination: Cursor,
        }
        #[derive(Deserialize)]
        struct Cursor {
            next: Option<serde_bytes::ByteBuf>,
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s");
        let listener = UnixListener::bind(&path).unwrap();
        let pages = pages.to_owned();
        let server = std::thread::spawn(move || {
            let mut cursor: Option<u8> = None;
            for (id, next, offline) in pages {
                let (mut peer, _) = listener.accept().unwrap();
                let n: usize = rmp_serde::from_read(&mut peer).unwrap();
                let mut frame = vec![0; n];
                peer.read_exact(&mut frame).unwrap();
                let (_, seq, _, [args]): (u8, u32, String, [Args; 1]) =
                    rmp_serde::from_slice(&frame).unwrap();
                assert_eq!(args.query["markAsRead"], false);
                assert_eq!(
                    args.pagination.next.map(|v| v.into_vec()),
                    cursor.map(|v| vec![v])
                );
                cursor = Some(next);
                let rows = if id == 0 && offline {
                    vec![]
                } else if id == 0 {
                    vec![json!({"state":3})]
                } else {
                    vec![
                        json!({"state":1,"valid":{"senderUsername":"eli","clientHeader":{},
                        "serverHeader":{"ctime":1000,"messageID":id},
                        "messageBody":{"messageType":1,"text":{"body":"sample"}}}}),
                    ]
                };
                let pagination = if next == 0 {
                    json!({})
                } else {
                    json!({"next":[next]})
                };
                let frame = rmp_serde::to_vec(&json!([1,seq,null,{
                    "offline":offline,"thread":{"messages":rows,"pagination":pagination}
                }]))
                .unwrap();
                peer.write_all(&rmp_serde::to_vec(&frame.len()).unwrap())
                    .unwrap();
                peer.write_all(&frame).unwrap();
            }
        });
        let request = Request::Thread(
            "dead".into(),
            HistoryQuery {
                goal: Some(Goal::Through(5)),
                ..Default::default()
            },
        );
        let (result, _) =
            futures_lite::future::block_on(Backend(path.clone()).request(request, None));
        // If the client stopped early, wake accept with EOF so the test fails
        // at read instead of hanging on the missing request.
        drop(std::os::unix::net::UnixStream::connect(path));
        server.join().unwrap();
        let Page::Thread(page) = result? else {
            unreachable!()
        };
        Ok(page)
    }

    #[test]
    fn history_follows_cursors_through_control_events() {
        let page = walk(&[(9, 11, false), (0, 12, false), (4, 13, false)]).unwrap();
        assert_eq!(
            page.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            [4, 9]
        );
        assert_eq!(page.newest, 9);
        assert_eq!(page.next, Some(vec![13]));
        assert!(matches!(
            walk(&[(9, 11, false), (8, 11, false)]),
            Err("Keybase returned a repeated history cursor.")
        ));
        let cached = walk(&[(9, 11, false), (8, 12, true)]).unwrap();
        assert!(cached.offline);
        assert_eq!(cached.messages.len(), 2);
        // Page 2 returning offline+empty must preserve earlier pages, newest, events, and cursor.
        let partial = walk(&[(9, 11, false), (0, 0, true)]).unwrap();
        assert!(partial.offline);
        assert_eq!(
            partial.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            [9]
        );
        assert_eq!(partial.newest, 9);
        assert_eq!(partial.events, 1);
        assert_eq!(partial.next, Some(vec![11]));
        // Page 1 offline+empty stays empty with events == 0.
        let empty = walk(&[(0, 0, true)]).unwrap();
        assert!(empty.offline);
        assert!(empty.messages.is_empty());
        assert_eq!(empty.events, 0);
        // Control-event-only page 1 followed by offline+empty page 2 stays events == 0.
        let control_then_offline = walk(&[(0, 11, false), (0, 0, true)]).unwrap();
        assert!(control_then_offline.offline);
        assert!(control_then_offline.messages.is_empty());
        assert_eq!(control_then_offline.events, 0);
    }
}

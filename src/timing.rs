//! One local sample per request, never per row, message, or animation frame.
use crate::chat::{Page, Request};
use std::time::{Duration, Instant};

pub struct Sample {
    operation: &'static str,
    start: Instant,
    pub transport: Duration,
    pub decode: Duration,
    pub bytes: usize,
    items: usize,
    success: bool,
}

impl Sample {
    pub fn start(request: &Request) -> Option<Self> {
        if std::env::var_os("KEYCAP_TIMINGS").as_deref() != Some("1".as_ref()) {
            return None;
        }
        Some(Self {
            operation: match request {
                Request::Inbox => "inbox",
                Request::Thread(_, q) if q.next.is_some() => "older",
                Request::Action { .. } => "action",
                Request::Thread(..) => "thread",
                Request::Send { .. } => "send",
                Request::Upload { .. } => "upload",
            },
            start: Instant::now(),
            transport: Duration::ZERO,
            decode: Duration::ZERO,
            bytes: 0,
            items: 0,
            success: false,
        })
    }

    pub fn decoded(&mut self, page: &Result<Page, &'static str>) {
        self.success = page.is_ok();
        self.items = match page {
            Ok(Page::Inbox(chats, _)) => chats.len(),
            Ok(Page::Thread(page)) => page.messages.len(),
            Ok(Page::Sent(_)) => 1,
            Err(_) => 0,
        };
    }

    pub fn report(self, view: Duration) {
        use std::io::Write;
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let _ = writeln!(
            std::io::stderr(),
            "keycap op={} ok={} bytes={} items={} transport_ms={:.2} decode_ms={:.2} view_ms={:.2} to_view_ms={:.2}",
            self.operation,
            self.success,
            self.bytes,
            self.items,
            ms(self.transport),
            ms(self.decode),
            ms(view),
            ms(self.start.elapsed())
        );
    }
}

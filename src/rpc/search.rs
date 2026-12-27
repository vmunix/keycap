//! Cross-chat message search over `chat.1.local.searchInbox` with streaming
//! `chat.1.chatUi.*` callbacks on the same RPC connection.
use super::*;
use serde_bytes::ByteBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub conv_id: String,
    pub conv_name: String,
    pub msg_id: u32,
    pub author: String,
    pub timestamp: i64,
    pub time: String,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchEvent {
    Hits(Vec<SearchHit>),
    Progress(i32),
    Done {
        percent_indexed: Option<i32>,
        offline: bool,
    },
    Error(&'static str),
}

pub async fn search_inbox(
    path: &Path,
    query: &str,
    events: &async_channel::Sender<SearchEvent>,
) -> Result<(), &'static str> {
    let mut socket = Async::<UnixStream>::connect(path)
        .await
        .map_err(|_| TRANSPORT)?;
    run(&mut socket, query, events).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchInboxArg<'a> {
    #[serde(rename = "sessionID")]
    session_id: i32,
    query: &'a str,
    opts: SearchOpts,
    names_only: bool,
    identify_behavior: u8,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchOpts {
    is_regex: bool,
    sent_by: &'static str,
    sent_to: &'static str,
    match_mentions: bool,
    sent_before: i64,
    sent_after: i64,
    max_hits: i32,
    max_messages: i32,
    before_context: i32,
    after_context: i32,
    reindex_mode: u8,
    max_convs_searched: i32,
    max_convs_hit: i32,
    max_name_convs: i32,
    max_teams: i32,
    max_bots: i32,
    skip_bot_cache: bool,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct CallHeader(
    u8,
    u32,
    String,
    IgnoredAny,
    #[serde(default)] Option<IgnoredAny>,
);

#[derive(Deserialize)]
#[allow(dead_code)]
struct CallFrame<T>(
    IgnoredAny,
    IgnoredAny,
    IgnoredAny,
    [T; 1],
    #[serde(default)] Option<IgnoredAny>,
);

#[derive(Deserialize)]
struct SessionArg {
    #[serde(rename = "sessionID")]
    session_id: i32,
}

#[derive(Deserialize)]
struct HitArg {
    #[serde(rename = "sessionID")]
    session_id: i32,
    #[serde(rename = "searchHit")]
    search_hit: RawInboxHit,
}

#[derive(Deserialize)]
struct StatusArg {
    #[serde(rename = "sessionID")]
    session_id: i32,
    status: RawIndexStatus,
}

#[derive(Deserialize)]
struct RawIndexStatus {
    #[serde(rename = "percentIndexed")]
    percent_indexed: i32,
}

#[derive(Deserialize)]
struct DoneArg {
    #[serde(rename = "sessionID")]
    session_id: i32,
    res: RawInboxDone,
}

#[derive(Deserialize)]
struct RawInboxDone {
    #[serde(default)]
    delegated: bool,
}

#[derive(Deserialize)]
struct SearchInboxRes {
    #[serde(default)]
    offline: bool,
    res: Option<RawInboxResults>,
}

#[derive(Deserialize)]
struct RawInboxResults {
    #[serde(default, deserialize_with = "nullable_list")]
    hits: Vec<RawInboxHit>,
    #[serde(default, rename = "percentIndexed")]
    percent_indexed: i32,
}

#[derive(Deserialize)]
struct RawInboxHit {
    #[serde(rename = "convID")]
    conv_id: ByteBuf,
    #[serde(default, rename = "convName")]
    conv_name: String,
    #[serde(default, deserialize_with = "nullable_list")]
    hits: Vec<RawHit>,
}

#[derive(Deserialize)]
struct RawHit {
    #[serde(rename = "hitMessage")]
    hit_message: RawUiMessage,
}

#[derive(Deserialize)]
struct RawUiMessage {
    state: u8,
    valid: Option<RawUiValid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUiValid {
    #[serde(rename = "messageID")]
    message_id: u32,
    ctime: i64,
    #[serde(default)]
    sender_username: String,
    sender_device_revoked_at: Option<IgnoredAny>,
    #[serde(default, with = "serde_bytes")]
    body_summary: Vec<u8>,
    #[serde(default)]
    is_ephemeral: bool,
    #[serde(default)]
    is_ephemeral_expired: bool,
    message_body: Option<Body>,
}

fn format_hit_time(ms: i64, zone: &TimeZone) -> String {
    let Ok(ts) = Timestamp::from_millisecond(ms) else {
        return String::new();
    };
    let local = ts.to_zoned_datetime(zone.clone());
    let now = Timestamp::now().to_zoned_datetime(zone.clone());
    if local.year() == now.year() {
        local.strftime("%b %d · %H:%M").to_string()
    } else {
        local.strftime("%b %d, %Y").to_string()
    }
}

fn convert_hits(raw: RawInboxHit, zone: &TimeZone) -> Vec<SearchHit> {
    let conv_id = hex::encode(raw.conv_id.as_ref());
    let conv_name = raw.conv_name;
    let mut out = Vec::new();
    for item in raw.hits {
        if item.hit_message.state != 1 {
            continue;
        }
        let Some(valid) = item.hit_message.valid else {
            continue;
        };
        if valid.is_ephemeral || valid.is_ephemeral_expired {
            continue;
        }
        // Thread view renders only text (1) and attachment (2) messages; skip
        // system/flip hits that would jump to a message the thread hides.
        if let Some(body) = &valid.message_body
            && !matches!(body.kind, 1 | 2)
        {
            continue;
        }
        let summary = String::from_utf8_lossy(&valid.body_summary).into_owned();
        let body = if !summary.trim().is_empty() {
            summary
        } else if let Some(body) = valid.message_body {
            match body.kind {
                1 => body
                    .text
                    .map(|t| String::from_utf8_lossy(&t.body).into_owned())
                    .unwrap_or_default(),
                2 => body
                    .attachment
                    .map(|a| a.label())
                    .unwrap_or_else(|| "[Attachment]".into()),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        if body.trim().is_empty() {
            continue;
        }
        let author = author_label(valid.sender_username, valid.sender_device_revoked_at);
        let excerpt = crate::actions::excerpt(&author, &body);
        out.push(SearchHit {
            conv_id: conv_id.clone(),
            conv_name: conv_name.clone(),
            msg_id: valid.message_id,
            author,
            timestamp: valid.ctime,
            time: format_hit_time(valid.ctime, zone),
            excerpt,
        });
    }
    out
}

async fn run(
    socket: &mut Async<UnixStream>,
    query: &str,
    events: &async_channel::Sender<SearchEvent>,
) -> Result<(), &'static str> {
    let zone = TimeZone::system();
    let args = SearchInboxArg {
        session_id: 1,
        query,
        opts: SearchOpts {
            is_regex: false,
            sent_by: "",
            sent_to: "",
            match_mentions: false,
            sent_before: 0,
            sent_after: 0,
            max_hits: 20,
            max_messages: 2000,
            before_context: 0,
            after_context: 0,
            // POSTSEARCH_SYNC (= 2) streams already-indexed hits immediately
            // and then indexes remaining chats while reporting progress.
            reindex_mode: 2,
            max_convs_searched: 0,
            max_convs_hit: 30,
            max_name_convs: 0,
            max_teams: 0,
            max_bots: 0,
            skip_bot_cache: true,
        },
        names_only: false,
        identify_behavior: 1,
    };
    let mut frame = call(socket, 1, "chat.1.local.searchInbox", args).await?;
    let mut delegated = false;
    loop {
        if let Ok(CallHeader(0, seq, method, _, _)) = rmp_serde::from_slice(&frame) {
            match method.as_str() {
                "chat.1.chatUi.chatSearchInboxHit" => {
                    let CallFrame(_, _, _, [arg], _): CallFrame<HitArg> =
                        rmp_serde::from_slice(&frame).map_err(|_| INVALID)?;
                    if arg.session_id != 1 {
                        return Err(INVALID);
                    }
                    let hits = convert_hits(arg.search_hit, &zone);
                    if !hits.is_empty() && events.send(SearchEvent::Hits(hits)).await.is_err() {
                        return Ok(());
                    }
                }
                "chat.1.chatUi.chatSearchIndexStatus" => {
                    let CallFrame(_, _, _, [arg], _): CallFrame<StatusArg> =
                        rmp_serde::from_slice(&frame).map_err(|_| INVALID)?;
                    if arg.session_id != 1 {
                        return Err(INVALID);
                    }
                    if events
                        .send(SearchEvent::Progress(arg.status.percent_indexed))
                        .await
                        .is_err()
                    {
                        return Ok(());
                    }
                }
                "chat.1.chatUi.chatSearchInboxDone" => {
                    let CallFrame(_, _, _, [arg], _): CallFrame<DoneArg> =
                        rmp_serde::from_slice(&frame).map_err(|_| INVALID)?;
                    if arg.session_id != 1 {
                        return Err(INVALID);
                    }
                    delegated = arg.res.delegated;
                }
                "chat.1.chatUi.chatSearchInboxStart"
                | "chat.1.chatUi.chatSearchConvHits"
                | "chat.1.chatUi.chatSearchTeamHits"
                | "chat.1.chatUi.chatSearchBotHits"
                | "chat.1.chatUi.chatSearchHit" => {
                    let CallFrame(_, _, _, [arg], _): CallFrame<SessionArg> =
                        rmp_serde::from_slice(&frame).map_err(|_| INVALID)?;
                    if arg.session_id != 1 {
                        return Err(INVALID);
                    }
                }
                _ => return Err(INVALID),
            }
            let response = rmp_serde::to_vec(&(1u8, seq, (), ())).map_err(|_| INVALID)?;
            write_frame(socket, &response).await?;
            frame = read_frame(socket).await?;
            continue;
        }
        let response: SearchInboxRes = reply(1, &frame)?;
        let percent_indexed = if let Some(res) = response.res {
            let mut final_hits = Vec::new();
            for raw in res.hits {
                final_hits.extend(convert_hits(raw, &zone));
            }
            if !final_hits.is_empty() {
                let _ = events.send(SearchEvent::Hits(final_hits)).await;
            }
            (!delegated).then_some(res.percent_indexed)
        } else {
            None
        };
        let _ = events
            .send(SearchEvent::Done {
                percent_indexed,
                offline: response.offline,
            })
            .await;
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_search_inbox_hits_progress_and_acks_all_ui_callbacks() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Req {
                #[serde(rename = "sessionID")]
                session_id: i32,
                query: String,
                names_only: bool,
                opts: ReqOpts,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ReqOpts {
                max_hits: i32,
                reindex_mode: u8,
            }
            let (_, seq, method, [req]): (u8, u32, String, [Req; 1]) =
                rmp_serde::from_slice(&read_test_frame(&mut peer)).unwrap();
            assert_eq!(method, "chat.1.local.searchInbox");
            assert_eq!(req.session_id, 1);
            assert_eq!(req.query, "panic");
            assert!(!req.names_only);
            assert!(req.opts.max_hits > 0);
            assert_eq!(req.opts.reindex_mode, 2);

            let send_cb = |peer: &mut UnixStream,
                           cb_seq: u32,
                           cb_method: &str,
                           payload: serde_json::Value| {
                write_test_frame(
                    peer,
                    &rmp_serde::to_vec(&json!([0, cb_seq, cb_method, [payload], {}])).unwrap(),
                );
                let ack: serde_json::Value = rmp_serde::from_slice(&read_test_frame(peer)).unwrap();
                assert_eq!(ack, json!([1, cb_seq, null, null]));
            };

            send_cb(
                &mut peer,
                10,
                "chat.1.chatUi.chatSearchInboxStart",
                json!({"sessionID": 1}),
            );
            send_cb(
                &mut peer,
                11,
                "chat.1.chatUi.chatSearchBotHits",
                json!({"sessionID": 1, "hits": {"hits": []}}),
            );
            send_cb(
                &mut peer,
                12,
                "chat.1.chatUi.chatSearchIndexStatus",
                json!({"sessionID": 1, "status": {"percentIndexed": 45}}),
            );

            // Send a streaming hit with binary convID bytes, including an ephemeral message that must be filtered.
            #[derive(Serialize)]
            struct BinHitArg<'a> {
                #[serde(rename = "sessionID")]
                session_id: i32,
                #[serde(rename = "searchHit")]
                search_hit: BinInboxHit<'a>,
            }
            #[derive(Serialize)]
            struct BinInboxHit<'a> {
                #[serde(rename = "convID")]
                conv_id: ByteBuf,
                #[serde(rename = "convName")]
                conv_name: &'a str,
                hits: Vec<serde_json::Value>,
            }
            let hit_frame = rmp_serde::to_vec_named(&(
                0u8,
                13u32,
                "chat.1.chatUi.chatSearchInboxHit",
                [BinHitArg {
                    session_id: 1,
                    search_hit: BinInboxHit {
                        conv_id: ByteBuf::from(vec![0xde, 0xad]),
                        conv_name: "forge #api",
                        hits: vec![
                            json!({
                                "hitMessage": {
                                    "state": 1,
                                    "valid": {
                                        "messageID": 42,
                                        "ctime": 1_700_000_000_000i64,
                                        "senderUsername": "maya",
                                        "bodySummary": "fixed the panic in parser",
                                        "isEphemeral": false,
                                        "isEphemeralExpired": false
                                    }
                                }
                            }),
                            json!({
                                "hitMessage": {
                                    "state": 1,
                                    "valid": {
                                        "messageID": 43,
                                        "ctime": 1_700_000_001_000i64,
                                        "senderUsername": "maya",
                                        "bodySummary": "secret exploding panic",
                                        "isEphemeral": true,
                                        "isEphemeralExpired": false
                                    }
                                }
                            }),
                            json!({
                                "hitMessage": {
                                    "state": 1,
                                    "valid": {
                                        "messageID": 44,
                                        "ctime": 1_700_000_002_000i64,
                                        "senderUsername": "eli",
                                        "senderDeviceRevokedAt": 1_700_000_003_000i64,
                                        "bodySummary": "parser follow-up"
                                    }
                                }
                            }),
                        ],
                    },
                }],
            ))
            .unwrap();
            write_test_frame(&mut peer, &hit_frame);
            let ack: serde_json::Value =
                rmp_serde::from_slice(&read_test_frame(&mut peer)).unwrap();
            assert_eq!(ack, json!([1, 13, null, null]));

            send_cb(
                &mut peer,
                14,
                "chat.1.chatUi.chatSearchInboxDone",
                json!({"sessionID": 1, "res": {"numHits": 1, "numConvs": 1, "percentIndexed": 100}}),
            );
            write_test_frame(
                &mut peer,
                &rmp_serde::to_vec(&json!([
                    1,
                    seq,
                    null,
                    {"offline": false, "res": {"hits": [], "percentIndexed": 100}}
                ]))
                .unwrap(),
            );
        });

        let (tx, rx) = async_channel::unbounded();
        let mut socket = Async::new(client).unwrap();
        futures_lite::future::block_on(run(&mut socket, "panic", &tx)).unwrap();
        server.join().unwrap();
        drop(tx);

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], SearchEvent::Progress(45));
        let SearchEvent::Hits(hits) = &events[1] else {
            panic!("expected streamed hits");
        };
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].conv_id, "dead");
        assert_eq!(hits[0].conv_name, "forge #api");
        assert_eq!(hits[0].msg_id, 42);
        assert_eq!(hits[0].author, "maya");
        assert!(hits[0].excerpt.contains("fixed the panic in parser"));
        assert_eq!(hits[1].author, "eli (revoked device)");
        assert_eq!(hits[1].excerpt, "eli (revoked device)  parser follow-up");
        assert_eq!(
            events[2],
            SearchEvent::Done {
                percent_indexed: Some(100),
                offline: false,
            }
        );
    }

    #[test]
    fn rejects_wrong_session_id_and_unknown_callback_methods() {
        let run_case = |frame: Vec<u8>| {
            let (client, mut peer) = UnixStream::pair().unwrap();
            let server = std::thread::spawn(move || {
                let _req = read_test_frame(&mut peer);
                write_test_frame(&mut peer, &frame);
            });
            let (tx, _rx) = async_channel::unbounded();
            let mut socket = Async::new(client).unwrap();
            let result = futures_lite::future::block_on(run(&mut socket, "q", &tx));
            server.join().unwrap();
            result
        };
        let wrong_session = rmp_serde::to_vec(&json!([
            0,
            1,
            "chat.1.chatUi.chatSearchInboxStart",
            [{"sessionID": 99}]
        ]))
        .unwrap();
        assert_eq!(run_case(wrong_session), Err(INVALID));

        let bogus_method = rmp_serde::to_vec(&json!([
            0,
            1,
            "chat.1.chatUi.chatConfirmChannelDelete",
            [{"sessionID": 1}]
        ]))
        .unwrap();
        assert_eq!(run_case(bogus_method), Err(INVALID));

        // RPC error (201 = SIGNED_OUT) surfaces SIGNED_OUT cleanly.
        let signed_out = rmp_serde::to_vec(&json!([1, 1, {"code": 201}, null])).unwrap();
        assert_eq!(run_case(signed_out), Err(SIGNED_OUT));
    }

    #[test]
    fn handles_delegated_offline_null_res_and_body_fallback() {
        // Delegated search: percent_indexed must be None even though res.percentIndexed is 0,
        // and empty bodySummary falls back to messageBody.text.body.
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _req = read_test_frame(&mut peer);
            for (seq, method, payload) in [
                (
                    1,
                    "chat.1.chatUi.chatSearchConvHits",
                    json!({"sessionID": 1, "hits": {}}),
                ),
                (
                    2,
                    "chat.1.chatUi.chatSearchHit",
                    json!({"sessionID": 1, "searchHit": {}}),
                ),
                (
                    3,
                    "chat.1.chatUi.chatSearchInboxDone",
                    json!({"sessionID": 1, "res": {"numHits": 1, "numConvs": 1, "percentIndexed": 0, "delegated": true}}),
                ),
            ] {
                write_test_frame(
                    &mut peer,
                    &rmp_serde::to_vec(&json!([0, seq, method, [payload]])).unwrap(),
                );
                let _ack = read_test_frame(&mut peer);
            }
            #[derive(Serialize)]
            struct FinalRes<'a> {
                offline: bool,
                res: FinalInner<'a>,
            }
            #[derive(Serialize)]
            struct FinalInner<'a> {
                hits: Vec<FinalConv<'a>>,
                #[serde(rename = "percentIndexed")]
                percent_indexed: i32,
            }
            #[derive(Serialize)]
            struct FinalConv<'a> {
                #[serde(rename = "convID")]
                conv_id: ByteBuf,
                #[serde(rename = "convName")]
                conv_name: &'a str,
                hits: Vec<serde_json::Value>,
            }
            let reply = rmp_serde::to_vec_named(&(
                1u8,
                1u32,
                (),
                FinalRes {
                    offline: true,
                    res: FinalInner {
                        percent_indexed: 0,
                        hits: vec![FinalConv {
                            conv_id: ByteBuf::from(vec![0xab, 0xcd]),
                            conv_name: "ops #deploy",
                            hits: vec![json!({
                                "hitMessage": {
                                    "state": 1,
                                    "valid": {
                                        "messageID": 9,
                                        "ctime": 1_700_000_000_000i64,
                                        "senderUsername": "eli",
                                        "bodySummary": "",
                                        "messageBody": {
                                            "messageType": 1,
                                            "text": {"body": b"fallback body text"}
                                        }
                                    }
                                }
                            })],
                        }],
                    },
                },
            ))
            .unwrap();
            write_test_frame(&mut peer, &reply);
        });
        let (tx, rx) = async_channel::unbounded();
        let mut socket = Async::new(client).unwrap();
        futures_lite::future::block_on(run(&mut socket, "from:eli", &tx)).unwrap();
        server.join().unwrap();
        drop(tx);
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.len(), 2);
        let SearchEvent::Hits(hits) = &events[0] else {
            panic!("expected hits from final res");
        };
        assert_eq!(hits[0].conv_id, "abcd");
        assert!(hits[0].excerpt.contains("fallback body text"));
        assert_eq!(
            events[1],
            SearchEvent::Done {
                percent_indexed: None,
                offline: true,
            }
        );

        // Aborted or empty search returning res: null emits Done with percent_indexed: None.
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _req = read_test_frame(&mut peer);
            write_test_frame(
                &mut peer,
                &rmp_serde::to_vec(&json!([1, 1, null, {"offline": false, "res": null}])).unwrap(),
            );
        });
        let (tx, rx) = async_channel::unbounded();
        let mut socket = Async::new(client).unwrap();
        futures_lite::future::block_on(run(&mut socket, "ab", &tx)).unwrap();
        server.join().unwrap();
        assert_eq!(
            rx.try_recv().unwrap(),
            SearchEvent::Done {
                percent_indexed: None,
                offline: false,
            }
        );

        // Lossy UTF-8 in bodySummary decodes cleanly and non-displayable message types are skipped.
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let _req = read_test_frame(&mut peer);
            #[derive(Serialize)]
            struct RawValidBytes<'a> {
                #[serde(rename = "messageID")]
                message_id: u32,
                ctime: i64,
                #[serde(rename = "senderUsername")]
                sender_username: &'a str,
                #[serde(rename = "bodySummary")]
                body_summary: ByteBuf,
                #[serde(rename = "messageBody")]
                message_body: serde_json::Value,
            }
            #[derive(Serialize)]
            struct RawMsg<'a> {
                state: u8,
                valid: RawValidBytes<'a>,
            }
            #[derive(Serialize)]
            struct RawHitWrap<'a> {
                #[serde(rename = "hitMessage")]
                hit_message: RawMsg<'a>,
            }
            #[derive(Serialize)]
            struct RawConv<'a> {
                #[serde(rename = "convID")]
                conv_id: ByteBuf,
                #[serde(rename = "convName")]
                conv_name: &'a str,
                hits: Vec<RawHitWrap<'a>>,
            }
            #[derive(Serialize)]
            struct ResInner<'a> {
                hits: Vec<RawConv<'a>>,
                #[serde(rename = "percentIndexed")]
                percent_indexed: i32,
            }
            #[derive(Serialize)]
            struct ResOuter<'a> {
                offline: bool,
                res: ResInner<'a>,
            }
            let frame = rmp_serde::to_vec_named(&(
                1u8,
                1u32,
                (),
                ResOuter {
                    offline: false,
                    res: ResInner {
                        percent_indexed: 100,
                        hits: vec![RawConv {
                            conv_id: ByteBuf::from(vec![0x12]),
                            conv_name: "forge #api",
                            hits: vec![
                                RawHitWrap {
                                    hit_message: RawMsg {
                                        state: 1,
                                        valid: RawValidBytes {
                                            message_id: 7,
                                            ctime: 1_700_000_000_000,
                                            sender_username: "eli",
                                            body_summary: ByteBuf::from(b"bad \xff utf8".to_vec()),
                                            message_body: json!({"messageType": 1}),
                                        },
                                    },
                                },
                                RawHitWrap {
                                    hit_message: RawMsg {
                                        state: 1,
                                        valid: RawValidBytes {
                                            message_id: 8,
                                            ctime: 1_700_000_001_000,
                                            sender_username: "eli",
                                            body_summary: ByteBuf::from(b"joined".to_vec()),
                                            message_body: json!({"messageType": 11}),
                                        },
                                    },
                                },
                            ],
                        }],
                    },
                },
            ))
            .unwrap();
            write_test_frame(&mut peer, &frame);
        });
        let (tx, rx) = async_channel::unbounded();
        let mut socket = Async::new(client).unwrap();
        futures_lite::future::block_on(run(&mut socket, "utf8", &tx)).unwrap();
        server.join().unwrap();
        let SearchEvent::Hits(hits) = rx.try_recv().unwrap() else {
            panic!("expected hits");
        };
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].msg_id, 7);
        assert!(hits[0].excerpt.contains("bad \u{fffd} utf8"));
    }
}

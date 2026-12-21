use super::*;
use axum::{Router, routing::get};
use tokio::sync::Barrier;

fn fixture() -> Offer {
    Offer {
        key: Uuid::new_v4(),
        pipe: Uuid::new_v4(),
        device: "test-device".into(),
        cloud: true,
        lan: None,
    }
}

#[test]
fn proof_is_scoped_to_pipe_role_lane_and_nonce() {
    let mut offer = fixture();
    let n = Uuid::new_v4();
    let proof = offer.proof("viewer-video", n);
    assert_ne!(proof, offer.proof("viewer-video", Uuid::new_v4()));
    assert_ne!(proof, offer.proof("host-video", n));
    assert_ne!(proof, offer.proof("viewer-input", n));
    offer.pipe = Uuid::new_v4();
    assert_ne!(proof, offer.proof("viewer-video", n));
    for addr in [
        Ipv4Addr::LOCALHOST,
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(203, 0, 113, 1),
    ] {
        offer.lan = Some(addr);
        assert!(offer.address().is_err());
    }
    offer.lan = Some(Ipv4Addr::new(192, 168, 10, 8));
    assert!(offer.address().is_ok());
}

// No desktop or OS input. The test peer withholds video until the other
// two sockets have returned independent replies.
async fn peer(
    State((o, barrier)): State<(Offer, Arc<Barrier>)>,
    Path(lane): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    assert_eq!(headers["x-lingkong-device"], o.device);
    assert_eq!(headers["x-lingkong-pipe"], o.pipe.to_string());
    ws.on_upgrade(move |socket| async move {
        let mut wire = Wire::Direct(Box::new(socket));
        let hello: Value = wire.read_json().await.unwrap();
        let nonce = Uuid::parse_str(hello["nonce"].as_str().unwrap()).unwrap();
        assert_eq!(hello["auth"], o.proof(&format!("viewer-{lane}"), nonce));
        wire.write_json(&json!({"ready":o.proof(&format!("host-{lane}"),nonce)}))
            .await
            .unwrap();
        let msg: Value = wire.read_json().await.unwrap();
        if lane == "video" {
            assert_eq!(msg["width"], 1280);
            barrier.wait().await;
            let meta = json!({"ok":true,"monitor":0,"frame":17});
            wire.send(v3::pack(&meta, b"sample").unwrap())
                .await
                .unwrap();
            let _ = wire.read_json::<Viewport>().await;
        } else {
            match &lane[..] {
                "input" => assert_eq!(msg["sequence"], 9),
                "mcp" => assert_eq!(msg["method"], "tools/call"),
                _ => panic!("unexpected lane"),
            }
            wire.write_json(&json!({"ok":true,"channel":lane}))
                .await
                .unwrap();
        }
    })
}

#[tokio::test]
async fn stalled_video_does_not_block_input_or_mcp() {
    let offer = fixture();
    let barrier = Arc::new(Barrier::new(2));
    let router = Router::new()
        .route("/ws/v3/viewer/{lane}", get(peer))
        .with_state((offer.clone(), barrier.clone()));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/relay/test-device", socket.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let t = Arc::new(Transport::default());
    t.connect(&reqwest::Client::new(), &base, &json!({"offer":offer}))
        .await
        .unwrap();
    assert_eq!(t.status()["transport"], "relay");
    assert_eq!(t.status()["offerLan"], false);
    let id = Uuid::new_v4();
    let frame: Request =
        serde_json::from_value(json!({"id":id,"action":"frame","width":1280})).unwrap();
    let input: Request =
        serde_json::from_value(json!({"id":id,"action":"input","sequence":9})).unwrap();
    let control = async {
        let key = t.send(&input).await.unwrap().unwrap();
        assert_eq!(key["channel"], "input");
        let answer = t.ai_call(&json!({"method":"tools/call"})).await.unwrap();
        assert_eq!(answer["channel"], "mcp");
        barrier.wait().await;
    };
    let (image, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(t.send(&frame), control)
    })
    .await
    .unwrap();
    let image = image.unwrap().unwrap();
    assert_eq!(image["frame"], 17);
    assert_eq!(image["image"], B64.encode(b"sample"));
    assert_eq!(t.choose("auto", true).await.unwrap()["transport"], "relay");
    t.inner.lock().lan_ms = Some(3);
    assert_eq!(t.status()["offerLan"], true);
    assert_eq!(t.choose("relay", false).await.unwrap()["offerLan"], false);
    assert_eq!(t.choose("relay", true).await.unwrap()["pinnedRelay"], true);
    assert!(t.choose("auto", true).await.is_err());
    assert!(t.choose("lan", true).await.is_err());
    assert_eq!(t.status()["transport"], "relay");
    // The peer closed just its video socket. A second read must return a
    // recovery marker instead of doing an extra legacy round trip inline.
    assert_eq!(
        t.send(&frame).await.unwrap().unwrap(),
        json!({"ok":true,"recovering":true})
    );
    assert_eq!(t.status()["transport"], "v2");
    server.abort();
}

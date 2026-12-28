use axum::{Router, routing::get};
use hoshina_core::{ServerOptions, start_server};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

async fn get_json(client: &reqwest::Client, url: &str) -> Value {
    let resp = client.get(url).send().await.unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    assert!(status.is_success(), "GET {url} failed ({status}): {text}");
    serde_json::from_str(&text).unwrap()
}

async fn send_json(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    body: &Value,
    extra_header: Option<(&str, &str)>,
) -> Value {
    let mut req = client
        .request(method.clone(), url)
        .header("content-type", "application/json")
        .body(serde_json::to_string(body).unwrap());
    if let Some((k, v)) = extra_header {
        req = req.header(k, v);
    }
    let resp = req.send().await.unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    assert!(
        status.is_success(),
        "{method} {url} failed ({status}): {text}"
    );
    if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap()
    }
}

#[tokio::test]
async fn core_studio_vpn_failover_and_mcp_e2e() {
    // Allow loopback subscription fetch in test environment
    unsafe {
        std::env::set_var("ALLOW_PRIVATE_SUBSCRIPTIONS", "1");
    }

    // 0. Spin up a tiny mock airport YAML subscription endpoint
    let mock_yaml = "proxies:\n  - name: Tokyo-SS\n    type: ss\n    server: 198.51.100.10\n    port: 8388\n    cipher: aes-128-gcm\n    password: test-password\n";
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_addr = mock_listener.local_addr().unwrap();
    let mock_app = Router::new().route("/sub.yaml", get(move || async move { mock_yaml }));
    let mock_task = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_app).await;
    });

    let server = start_server(ServerOptions {
        database_url: "sqlite::memory:".into(),
        bind_addr: "127.0.0.1:0".into(),
        auto_start_vpn: false,
        enable_cors: true,
    })
    .await
    .expect("start embedded hoshina-core server");

    let client = reqwest::Client::new();
    let base = &server.base_url;

    // 1. Health check
    let health = get_json(&client, &format!("{base}/api/health")).await;
    assert_eq!(health["ok"], true);

    // 2. Settings roundtrip
    let mut settings = get_json(&client, &format!("{base}/api/settings")).await;
    settings["base_url"] = json!("https://sub.example.com");
    let saved_settings = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/settings"),
        &settings,
        None,
    )
    .await;
    assert_eq!(saved_settings["base_url"], "https://sub.example.com");

    // 3. Create external subscription source & verify parsed node count
    let sub = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/subscriptions"),
        &json!({
            "id": "mock-airport",
            "name": "Mock Airport",
            "url": format!("http://{mock_addr}/sub.yaml"),
            "auto_update_hours": 6
        }),
        None,
    )
    .await;
    assert_eq!(sub["id"], "mock-airport");
    assert_eq!(sub["nodes_count"], 1);

    // 3b. Quick one-shot batch import -> auto-provisions built-in "default" outbound subscription & starts meow-rs!
    let quick = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/subscriptions/quick-import"),
        &json!({
            "text": format!("http://{mock_addr}/sub.yaml\nhttp://{mock_addr}/sub.yaml?extra=1"),
            "auto_start": true
        }),
        None,
    )
    .await;
    assert_eq!(quick["imported"].as_array().unwrap().len(), 1);
    assert_eq!(quick["refreshed"].as_array().unwrap().len(), 1);
    assert_eq!(quick["default_profile"]["id"], "default");
    assert_eq!(quick["vpn"]["state"], "running");

    // Verify /sub/default serves valid Clash YAML immediately out-of-the-box
    let sub_yaml_resp = client
        .get(format!("{base}/sub/default"))
        .send()
        .await
        .unwrap();
    assert!(sub_yaml_resp.status().is_success());
    let sub_yaml = sub_yaml_resp.text().await.unwrap();
    assert!(sub_yaml.contains("Tokyo-SS"));
    assert!(sub_yaml.contains("节点选择"));

    // 3c. Visual Rule Presets -> toggle ad_block & region/AI groups, verify /sub/default updates automatically!
    let saved_presets = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/rules/presets"),
        &json!({
            "auto_speedtest": true,
            "filter_info_nodes": true,
            "region_groups": true,
            "ai_media_groups": true,
            "china_direct": true,
            "lan_direct": true,
            "ad_block": true
        }),
        None,
    )
    .await;
    assert_eq!(saved_presets["ad_block"], true);
    let sub_yaml2 = client
        .get(format!("{base}/sub/default"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(sub_yaml2.contains("日本节点"));
    assert!(sub_yaml2.contains("AI 服务"));
    assert!(sub_yaml2.contains("doubleclick.net,REJECT"));

    // 3d. Zero-config Home-Tunnel Pairing (`hoshina-pair://v1/...`) & Daemon Connect URI
    let host_pair = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/vpn/tunnel/host"),
        &json!({
            "nfrp_uri": "frp://secret@frp.example.com:7000/18388",
            "start_now": false
        }),
        None,
    )
    .await;
    let pair_code = host_pair["pair_code"].as_str().unwrap().to_owned();
    assert!(pair_code.starts_with("hoshina-pair://v1/"));
    let joined_pair = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/vpn/tunnel/join"),
        &json!({
            "pair_code": pair_code,
            "start_now": false
        }),
        None,
    )
    .await;
    assert_eq!(joined_pair["role"], "client");
    let daemon_uri = get_json(&client, &format!("{base}/api/daemon/connect-uri")).await;
    assert!(daemon_uri["connect_uri"].as_str().unwrap().starts_with("hoshina-daemon://"));
    // Turn tunnel suite back off so subsequent default-off assertions in this test remain intact
    let _ = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/vpn/preferences"),
        &json!({
            "auto_start": false,
            "mixed_port": 7890,
            "allow_lan": true,
            "enable_tunnel_suite": false,
            "enable_bridge": false,
            "allow_inbound_loopback": false
        }),
        None,
    )
    .await;

    // 4. Create publication profile & run Boa JS transform in-process
    let profile_payload = json!({
        "id": "home-main",
        "name": "Home Main",
        "subscription_ids": ["mock-airport"],
        "yaml_config": {"mode": "rule", "mixed-port": 7890},
        "template_mode": "independent",
        "script": "function main(config, profile) { console.log('profile=' + profile); config.mode = 'rule'; return config; }",
        "node_filters": []
    });
    let _ = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/profiles"),
        &profile_payload,
        None,
    )
    .await;

    let tested = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/profiles/home-main/test"),
        &json!({"profile": "work"}),
        None,
    )
    .await;
    assert_eq!(tested["output"]["mode"], "rule");
    assert_eq!(tested["nodes_count"], 1);

    // 5. Verify P2P/FRP tunnel suite is OFF by default and meow-rs opens no bridge port
    let default_prefs = get_json(&client, &format!("{base}/api/vpn/preferences")).await;
    assert_eq!(default_prefs["enable_tunnel_suite"], false);
    assert_eq!(default_prefs["enable_bridge"], false);

    let vpn_snap = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/vpn/start"),
        &json!({"kind": "direct", "id": "direct", "tun": false}),
        None,
    )
    .await;
    assert_eq!(vpn_snap["state"], "running");
    assert_eq!(vpn_snap["core"], "meow-rs");
    assert!(vpn_snap["mixed_port"].as_u64().unwrap_or(0) > 0);
    assert!(vpn_snap["bridge_port"].is_null());

    let nodes = get_json(&client, &format!("{base}/api/vpn/nodes")).await;
    assert!(nodes["groups"].is_array());

    // 5b. Live proxy mode switching (Rule / Global / Direct) + Cross-platform OS adaptation APIs
    let mode_global = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/vpn/mode"),
        &json!({"mode": "global"}),
        None,
    )
    .await;
    assert_eq!(mode_global["mode"], "global");

    let mode_rule = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/vpn/mode"),
        &json!({"mode": "rule"}),
        None,
    )
    .await;
    assert_eq!(mode_rule["mode"], "rule");

    let plat_status = get_json(&client, &format!("{base}/api/platform/status")).await;
    assert!(plat_status["os"].as_str().is_some());
    assert!(plat_status["shell_proxy_export"]
        .as_str()
        .unwrap_or("")
        .contains("http_proxy=http://127.0.0.1:"));
    assert!(plat_status["service_script"]
        .as_str()
        .is_some());

    let svc_script = get_json(&client, &format!("{base}/api/platform/service-script")).await;
    assert!(svc_script["service_script_title"].as_str().is_some());

    let mut android_cfg = get_json(&client, &format!("{base}/api/platform/android/config")).await;
    android_cfg["per_app_mode"] = json!("allow");
    android_cfg["package_list"] = json!(["com.android.chrome", "org.telegram.messenger"]);
    let saved_android = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/platform/android/config"),
        &android_cfg,
        None,
    )
    .await;
    assert_eq!(saved_android["per_app_mode"], "allow");
    assert_eq!(saved_android["package_list"].as_array().unwrap().len(), 2);

    // 6. Failover supervisor must refuse to start while tunnel suite is disabled,
    //    then succeed once explicitly enabled and auto-stop when disabled again.
    let nfrp_echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let nfrp_addr = nfrp_echo.local_addr().unwrap();
    let echo_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = nfrp_echo.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                if let Ok(n) = sock.read(&mut buf).await
                    && n > 0
                {
                    let _ = sock.write_all(&buf[..n]).await;
                }
            });
        }
    });

    let probe_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fo_port = probe_l.local_addr().unwrap().port();
    drop(probe_l);

    let fo_payload = json!({
        "enabled": true,
        "auto_start": false,
        "mode": "auto",
        "listen_port": fo_port,
        "p2p_socks5_port": 0,
        "p2p_target": "127.0.0.1:1",
        "nfrp_target": nfrp_addr.to_string(),
        "probe_interval_secs": 3
    });
    let rejected = client
        .post(format!("{base}/api/vpn/failover/start"))
        .header("content-type", "application/json")
        .body(serde_json::to_string(&fo_payload).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), reqwest::StatusCode::BAD_REQUEST);
    let rejected_body: Value = serde_json::from_str(&rejected.text().await.unwrap()).unwrap();
    assert_eq!(rejected_body["error"], "TUNNEL_SUITE_DISABLED");

    // Explicitly enable tunnel suite
    let mut enabled_prefs = default_prefs.clone();
    enabled_prefs["enable_tunnel_suite"] = json!(true);
    enabled_prefs["enable_bridge"] = json!(true);
    let _ = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/vpn/preferences"),
        &enabled_prefs,
        None,
    )
    .await;

    let fo_status = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/vpn/failover/start"),
        &fo_payload,
        None,
    )
    .await;
    assert_eq!(fo_status["state"], "running");

    // Send bytes through failover listener; P2P (port 1) fails -> transparently routes to NFrp echo!
    let mut s = TcpStream::connect(("127.0.0.1", fo_port)).await.unwrap();
    s.write_all(b"ping-failover").await.unwrap();
    let mut out = [0u8; 13];
    tokio::time::timeout(Duration::from_secs(3), s.read_exact(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&out, b"ping-failover");

    let fo_after = get_json(&client, &format!("{base}/api/vpn/failover/status")).await;
    assert_eq!(fo_after["active_path"], "nfrp");

    // Turning off tunnel suite automatically stops running failover / p2p / nfrp
    let _ = send_json(
        &client,
        reqwest::Method::PUT,
        &format!("{base}/api/vpn/preferences"),
        &default_prefs,
        None,
    )
    .await;
    let fo_stopped = get_json(&client, &format!("{base}/api/vpn/failover/status")).await;
    assert_eq!(fo_stopped["state"], "stopped");

    // 7. MCP admin index + toggle
    let mcp_before = get_json(&client, &format!("{base}/api/mcp")).await;
    assert_eq!(mcp_before["enabled"], false);
    let _ = send_json(
        &client,
        reqwest::Method::POST,
        &format!("{base}/api/mcp/toggle"),
        &json!({"enabled": true}),
        Some(("X-Studio-MCP", "1")),
    )
    .await;
    let mcp_after = get_json(&client, &format!("{base}/api/mcp")).await;
    assert_eq!(mcp_after["enabled"], true);

    // 8. Stop everything cleanly
    let _ = client
        .post(format!("{base}/api/vpn/failover/stop"))
        .send()
        .await
        .unwrap();
    let _ = client
        .post(format!("{base}/api/vpn/stop"))
        .send()
        .await
        .unwrap();
    echo_task.abort();
    mock_task.abort();
    server.stop().await;
}

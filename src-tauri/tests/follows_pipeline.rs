use live_recorder_lib::config::AppPaths;
use live_recorder_lib::covers::COVER_TTL_MS;
use live_recorder_lib::follows::FollowService;
use live_recorder_lib::library::Library;
use live_recorder_lib::media::MediaServer;
use live_recorder_lib::net::NetworkConfig;
use live_recorder_lib::plugins::manager::PluginManager;
use live_recorder_lib::util;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

const COVER_BYTES: &[u8] = b"RIFF\x04\x00\x00\x00WEBP";

fn start_cover_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/webp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                COVER_BYTES.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(COVER_BYTES);
            let _ = stream.flush();
        }
    });
    port
}

fn write_mock_plugin(dir: &Path, port: u16) {
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(
        dir.join("live-recorder-plugin.json"),
        r#"{
            "schemaVersion": 1,
            "id": "dev.test.follows",
            "name": "Follows Test",
            "version": "1.0.0",
            "apiVersion": 1,
            "entry": "dist/index.js",
            "match": ["http://127.0.0.1/*"],
            "permissions": { "network": ["127.0.0.1"] }
        }"#,
    )
    .unwrap();
    let js = format!(
        r#"export default {{
  resolve(ctx, input) {{
    if (input.url.indexOf("/offline") >= 0) {{
      return {{ title: "Offline Host", author: "Offline Author", avatarUrl: "http://127.0.0.1:{port}/cover.webp", live: false, qualities: [], message: "主播当前未开播" }};
    }}
    if (input.url.indexOf("/broken") >= 0) {{
      ctx.fail("UPSTREAM", "mock upstream failure");
    }}
    return {{
      title: "Mock Live",
      author: "Mock Host",
      avatarUrl: "http://127.0.0.1:{port}/cover.webp",
      live: true,
      qualities: [{{ id: "source", label: "Source", url: "http://127.0.0.1:{port}/live.m3u8", protocol: "hls" }}],
      defaultQualityId: "source"
    }};
  }}
}};
"#
    );
    fs::write(dir.join("dist/index.js"), js).unwrap();
}

fn http_get(base: &str, path: &str) -> (String, Vec<u8>) {
    let addr = base
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut stream = TcpStream::connect(&addr).unwrap();
    write!(
        stream,
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        path, addr
    )
    .unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(buf.len());
    let head = String::from_utf8_lossy(&buf[..sep]).to_string();
    let body = if sep + 4 <= buf.len() {
        buf[sep + 4..].to_vec()
    } else {
        Vec::new()
    };
    (head, body)
}

#[test]
fn follows_pipeline_with_mock_plugin() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(tmp.path().join("appdata"), tmp.path().join("out"));
    paths.ensure_dirs().unwrap();
    let cover_port = start_cover_server();
    let plugin_dir = tmp.path().join("mock-plugin");
    write_mock_plugin(&plugin_dir, cover_port);

    let library =
        Arc::new(Library::new(&paths.db_path, paths.thumbnails_dir.clone()).expect("library"));
    let media = MediaServer::start(library.clone()).expect("media");
    let plugins = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).expect("plugins");
    let staged = plugins
        .inspect_local_folder(&plugin_dir)
        .expect("stage mock plugin");
    let approved = staged.network_permissions.clone();
    plugins
        .activate_staged(&staged.staging_id, approved)
        .expect("activate mock plugin");
    let follows = FollowService::new(plugins.clone(), library.clone(), paths.covers_dir.clone(), NetworkConfig::direct());

    // 1. Add live link: metadata + local cover cache + local media route.
    let live_url = "http://127.0.0.1/live";
    let added = follows.add(live_url).expect("add live follow");
    assert_eq!(added.follow.status, "live");
    assert_eq!(added.follow.title, "Mock Live");
    assert_eq!(added.follow.author.as_deref(), Some("Mock Host"));
    assert_eq!(added.follow.plugin_id.as_deref(), Some("dev.test.follows"));
    let cover = PathBuf::from(added.follow.cover_path.clone().expect("cover cached"));
    assert!(cover.starts_with(&paths.covers_dir));
    assert!(cover.is_file());
    assert_eq!(cover.extension().and_then(|e| e.to_str()), Some("webp"));
    let (head, body) = http_get(
        &media.base_url(),
        &format!("/follow-cover/{}", added.follow.id),
    );
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "cover response: {}",
        &head[..head.len().min(200)]
    );
    assert!(head
        .to_ascii_lowercase()
        .contains("content-type: image/webp"));
    assert_eq!(body, COVER_BYTES);

    // 2. Persistence with a fresh connection to the same SQLite file.
    let reopened = Library::new(&paths.db_path, paths.thumbnails_dir.clone()).unwrap();
    let persisted = reopened
        .follow_get_by_url(live_url)
        .unwrap()
        .expect("persisted follow");
    assert_eq!(persisted.id, added.follow.id);
    assert_eq!(persisted.title, "Mock Live");
    assert_eq!(persisted.status, "live");
    assert_eq!(persisted.refresh_interval_seconds, 1800);
    assert!(cover.is_file());

    // 3. Offline and broken links are still persisted, with a warning.
    //    An offline result may still carry title/author/avatarUrl, so its cover is cached too.
    let offline = follows
        .add("http://127.0.0.1/offline")
        .expect("offline follow");
    assert_eq!(offline.follow.status, "offline");
    assert_eq!(offline.follow.title, "Offline Host");
    assert_eq!(offline.follow.author.as_deref(), Some("Offline Author"));
    assert!(offline.follow.avatar_url.is_some());
    assert!(offline.warning.as_deref().unwrap_or("").contains("未开播"));
    let offline_cover = PathBuf::from(
        offline
            .follow
            .cover_path
            .clone()
            .expect("offline cover cached"),
    );
    assert!(offline_cover.is_file());
    let (offline_head, offline_body) = http_get(
        &media.base_url(),
        &format!("/follow-cover/{}", offline.follow.id),
    );
    assert!(offline_head.starts_with("HTTP/1.1 200"));
    assert!(offline_head
        .to_ascii_lowercase()
        .contains("content-type: image/webp"));
    assert_eq!(offline_body, COVER_BYTES);
    assert!(library.follow_get(&offline.follow.id).unwrap().is_some());

    let broken = follows
        .add("http://127.0.0.1/broken")
        .expect("broken follow");
    assert_eq!(broken.follow.status, "unknown");
    assert!(broken
        .follow
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("mock upstream failure"));
    assert!(library.follow_get(&broken.follow.id).unwrap().is_some());

    // 4. Interval validation and scheduled due refresh (interval is per plugin group).
    assert!(follows.set_group_interval(Some("dev.test.follows"), 30).is_err());
    let scheduled = follows
        .set_group_interval(Some("dev.test.follows"), 60)
        .unwrap();
    assert_eq!(scheduled.refresh_interval_seconds, 60);
    assert_eq!(
        library
            .follow_get(&offline.follow.id)
            .unwrap()
            .unwrap()
            .refresh_interval_seconds,
        60
    );
    let mut due = library.follow_get(&offline.follow.id).unwrap().unwrap();
    let old_ms = util::now_ms() - 61_000;
    due.last_checked_ms = old_ms;
    library.follow_update_status(&due).unwrap();
    let changed = follows.refresh_due(util::now_ms());
    assert!(
        changed.changed >= 1,
        "due status refresh should report a change"
    );
    assert!(changed.refreshed.iter().any(|f| f.id == offline.follow.id));
    let checked = library.follow_get(&offline.follow.id).unwrap().unwrap();
    assert!(checked.last_checked_ms > old_ms);

    // Manual group refresh touches every follow in the group and reports a summary.
    let mut stale = library.follow_get(&added.follow.id).unwrap().unwrap();
    stale.last_checked_ms = old_ms;
    library.follow_update_status(&stale).unwrap();
    let group = follows.refresh_group(Some("dev.test.follows")).unwrap();
    assert_eq!(group.summary.total, 2);
    assert_eq!(group.summary.refreshed, 2);
    assert_eq!(group.summary.live, 1);
    assert_eq!(group.summary.failed, 0);
    assert_eq!(group.summary.skipped, 0);
    assert!(library.follow_get(&added.follow.id).unwrap().unwrap().last_checked_ms > old_ms);
    // The broken link never resolved a plugin, so it belongs to the unknown-plugin group.
    let unknown = follows.refresh_group(None).unwrap();
    assert_eq!(unknown.summary.total, 1);
    assert_eq!(unknown.summary.refreshed, 1);
    assert_eq!(unknown.summary.failed, 0);
    let all = follows.refresh_all().unwrap();
    assert_eq!(all.summary.total, 3);
    assert_eq!(all.summary.refreshed, 3);

    // Disabled interval is not refreshed.
    follows.set_group_interval(Some("dev.test.follows"), 0).unwrap();
    let mut disabled = library.follow_get(&offline.follow.id).unwrap().unwrap();
    disabled.last_checked_ms = old_ms;
    library.follow_update_status(&disabled).unwrap();
    assert_eq!(follows.refresh_due(util::now_ms()).changed, 0);

    // 5. Cover-only refresh when the cached cover is older than 24h.
    library
        .follow_set_cover_checked(&added.follow.id, util::now_ms() - COVER_TTL_MS - 5_000)
        .unwrap();
    let changed = follows.refresh_due(util::now_ms());
    assert!(changed.changed >= 1, "stale cover should be refreshed");
    let after_cover = library.follow_get(&added.follow.id).unwrap().unwrap();
    assert!(after_cover.cover_checked_ms > old_ms);
    assert!(cover.is_file());

    // 6. Removing deletes the link row, cached cover file, and media route.
    follows.remove(&added.follow.id).unwrap();
    assert!(library.follow_get(&added.follow.id).unwrap().is_none());
    assert!(!cover.is_file());
    let (gone, _) = http_get(
        &media.base_url(),
        &format!("/follow-cover/{}", added.follow.id),
    );
    assert!(
        gone.starts_with("HTTP/1.1 404"),
        "removed cover: {}",
        &gone[..gone.len().min(120)]
    );
}

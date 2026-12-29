//! Regression test for network permission approval on hot reload.

use live_recorder_lib::config::AppPaths;
use live_recorder_lib::net::NetworkConfig;
use live_recorder_lib::plugins::manager::PluginManager;
use std::fs;
use std::path::Path;

const PLUGIN_ID: &str = "dev.test.perms";

fn write_plugin(dir: &Path, domains: &[&str]) {
    fs::create_dir_all(dir.join("dist")).unwrap();
    let network = domains
        .iter()
        .map(|d| format!("\"{d}\""))
        .collect::<Vec<_>>()
        .join(",");
    fs::write(
        dir.join("live-recorder-plugin.json"),
        format!(
            r#"{{
                "schemaVersion": 1,
                "id": "{PLUGIN_ID}",
                "name": "Permission Test",
                "version": "1.0.0",
                "apiVersion": 1,
                "entry": "dist/index.js",
                "match": ["https://a.example.com/*"],
                "permissions": {{ "network": [{network}] }}
            }}"#
        ),
    )
    .unwrap();
    fs::write(
        dir.join("dist/index.js"),
        r#"export default {
            resolve() {
                return { live: true, title: "Test Live", qualities: [] };
            }
        };"#,
    )
    .unwrap();
}

#[test]
fn approving_new_permissions_keeps_previously_approved_domains() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(tmp.path().join("appdata"), tmp.path().join("recordings"));
    paths.ensure_dirs().unwrap();
    let manager = PluginManager::new(paths.clone(), false, NetworkConfig::direct()).expect("plugin manager");

    let source = tmp.path().join("plugin");
    write_plugin(&source, &["a.example.com", "b.example.com"]);
    let staged = manager
        .inspect_linked_folder(&source)
        .expect("stage plugin");
    assert_eq!(
        staged.network_permissions,
        vec!["a.example.com".to_string(), "b.example.com".to_string()]
    );
    let approved = staged.network_permissions.clone();
    let activated = manager
        .activate_staged(&staged.staging_id, approved)
        .expect("activate plugin");
    assert!(activated.reloaded);
    assert!(activated.issue.is_none());

    // A new version adds a third domain: reload only reports the new domain as pending.
    write_plugin(
        &source,
        &["a.example.com", "b.example.com", "c.example.com"],
    );
    let pending = manager.reload_plugin(PLUGIN_ID, None).expect("reload");
    let issue = pending.issue.expect("pending permission issue");
    assert_eq!(issue.kind, "pending_permissions");
    assert_eq!(issue.pending_network, vec!["c.example.com".to_string()]);

    // Confirming the pending delta must merge with the previously approved domains.
    let result = manager
        .reload_plugin(PLUGIN_ID, Some(vec!["c.example.com".to_string()]))
        .expect("approve permissions");
    assert!(
        result.issue.is_none(),
        "unexpected issue: {:?}",
        result.issue
    );
    assert!(result.reloaded);

    let expected = vec![
        "a.example.com".to_string(),
        "b.example.com".to_string(),
        "c.example.com".to_string(),
    ];
    let views = manager.list_views();
    let view = views
        .iter()
        .find(|v| v.id == PLUGIN_ID)
        .expect("plugin view");
    assert!(view.loaded);
    assert!(view.issue.is_none());
    assert_eq!(view.approved_network, expected);
    assert_eq!(view.network_permissions, expected);

    let stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&paths.plugins_registry_path).unwrap()).unwrap();
    let stored_approved = stored["plugins"][0]["approvedNetwork"]
        .as_array()
        .expect("approvedNetwork in plugins.json")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(stored_approved, expected);

    // A plain reload afterwards stays loaded without asking for permissions again.
    let again = manager
        .reload_plugin(PLUGIN_ID, None)
        .expect("reload again");
    assert!(again.issue.is_none());
    let view = manager
        .list_views()
        .into_iter()
        .find(|v| v.id == PLUGIN_ID)
        .expect("plugin view");
    assert!(view.loaded);
    assert_eq!(view.approved_network, expected);
}

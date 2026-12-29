use super::*;

#[tokio::test]
async fn mcp_config_prints_json_and_toml_snippets_without_secrets_or_network() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = private_tempdir();
    save_admin(home.path(), &url, "adm_saved");
    let token = protocol::load_admin_credentials(&home.path().join("credentials.json"))
        .unwrap()
        .token;
    let home_text = home.path().to_str().unwrap();
    let env = [("MYRLET_HUB_URL", url.as_str()), ("MYRLET_HOME", home_text)];

    for args in [
        vec!["mcp", "config"],
        vec!["mcp", "config", "--client", "claude"],
        vec!["mcp", "config", "--client", "cursor"],
    ] {
        let (code, out, err) = run_with_env(&args, &env).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        let snippet: Value = serde_json::from_str(&out).unwrap();
        let server = &snippet["mcpServers"]["myrlet"];
        assert_eq!(server["command"], "myrlet", "{args:?}: {out}");
        assert_eq!(server["args"], json!(["mcp"]), "{args:?}: {out}");
        assert_eq!(server["env"]["MYRLET_HUB_URL"], url, "{args:?}: {out}");
        assert_eq!(server["env"]["MYRLET_HOME"], home_text, "{args:?}: {out}");
        assert!(!out.contains(&token) && !err.contains(&token));
    }

    let (code, out, err) = run_with_env(&["mcp", "config", "--client", "codex"], &env).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[mcp_servers.myrlet]"), "{out}");
    assert!(out.contains("command = \"myrlet\""), "{out}");
    assert!(out.contains("args = [\"mcp\"]"), "{out}");
    assert!(
        out.contains(&format!("MYRLET_HUB_URL = \"{url}\"")),
        "{out}"
    );
    assert!(
        out.contains(&format!("MYRLET_HOME = \"{home_text}\"")),
        "{out}"
    );
    assert!(!out.contains(&token) && !err.contains(&token));
    for client in ["claude", "cursor", "codex"] {
        let (_, raw, _) = run_with_env(&["mcp", "config", "--client", client], &env).await;
        let (code, json, err) =
            run_with_env(&["--json", "mcp", "config", "--client", client], &env).await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        assert_eq!(
            serde_json::from_str::<Value>(&json).unwrap(),
            json!({"snippet": raw})
        );
        assert!(!json.contains(&token) && !err.contains(&token));
    }
    assert!(
        hub.all().is_empty(),
        "mcp config must be read-only and offline"
    );

    let (code, _, err) = run_with_env(&["mcp", "config", "--client", "bogus"], &env).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--client"), "{err}");
}

#[tokio::test]
async fn mcp_config_uses_stored_hub_origin_and_default_operator_home() {
    let xdg = private_tempdir();
    let home = xdg.path().join("myrlet");
    protocol::ensure_private_dir(&home).unwrap();
    save_admin(&home, "https://hub.example", "adm_saved");
    let token = protocol::load_admin_credentials(&home.join("credentials.json"))
        .unwrap()
        .token;
    let home_text = home.to_str().unwrap();

    let (code, out, err) = run_with_env(
        &["mcp", "config", "--client", "codex"],
        &[("XDG_CONFIG_HOME", xdg.path().to_str().unwrap())],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(
        out.contains("MYRLET_HUB_URL = \"https://hub.example\""),
        "{out}"
    );
    assert!(
        out.contains(&format!("MYRLET_HOME = \"{home_text}\"")),
        "{out}"
    );
    assert!(!out.contains(&token) && !err.contains(&token));
}

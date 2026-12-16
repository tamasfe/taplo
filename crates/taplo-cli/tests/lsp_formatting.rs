#![cfg(all(feature = "lsp", not(target_family = "wasm")))]

use futures::{channel::mpsc::unbounded, SinkExt, StreamExt};
use serde_json::{json, Value};
use taplo_common::{config::Config, environment::native::NativeEnvironment};

#[test]
fn formatting_invalid_toml_returns_no_edits() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        let server = taplo_lsp::create_server();
        let env = NativeEnvironment::new();
        let cwd = std::env::current_dir().unwrap();
        let mut config = Config::default();
        config.prepare(&env, &cwd).unwrap();
        let world = taplo_lsp::create_world(env);
        world.set_default_config(config.into());

        let (sender, messages) = unbounded();
        let writer = sender.sink_map_err(std::io::Error::other);
        let uri = url::Url::from_file_path(cwd.join("formatting-test.toml")).unwrap();

        for request in [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "capabilities": {}
            }}),
            json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {
                "settings": {"schema": {"enabled": false}}
            }}),
            json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
                "textDocument": {
                    "uri": uri, "languageId": "toml", "version": 1, "text": "a = []\nb = asdf"
                }
            }}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting", "params": {
                "textDocument": {"uri": uri},
                "options": {"tabSize": 2, "insertSpaces": true}
            }}),
        ] {
            server
                .handle_message(
                    world.clone(),
                    serde_json::from_value(request).unwrap(),
                    writer.clone(),
                )
                .await
                .unwrap();
        }

        drop(writer);
        let messages: Vec<_> = messages.collect().await;
        assert!(messages.iter().any(|message| {
            message.method.as_deref() == Some("textDocument/publishDiagnostics")
                && message.params.as_ref().unwrap()["diagnostics"][0]["message"] == "expected value"
        }));

        let format_request_id = serde_json::from_value(json!(2)).unwrap();
        let response = messages
            .iter()
            .find(|message| message.id == format_request_id)
            .expect("formatting response");
        assert_eq!(response.error, None);
        assert_eq!(response.result, Some(Value::Null));
    });
}

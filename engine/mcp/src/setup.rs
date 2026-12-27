//! What to paste where, for each client. Only text: no client's settings are
//! ever touched.

use std::path::Path;

pub const CLIENTS: [&str; 6] = [
    "claude-code",
    "claude-desktop",
    "codex",
    "cursor",
    "vscode",
    "other",
];

/// Where it goes, and what.
pub fn snippet(client: &str, program: &Path) -> Option<(String, String)> {
    let path = program.display().to_string();
    let quoted = serde_json::json!(path).to_string();
    let servers = |key: &str, extra: &str| {
        format!(
            "{{\n  \"{key}\": {{\n    \"yap\": {{ {extra}\"command\": {quoted}, \"args\": [] }}\n  }}\n}}"
        )
    };
    let (place, text) = match client {
        "claude-code" => (
            "Run this in a terminal",
            format!("claude mcp add --scope user yap -- \"{path}\""),
        ),
        "claude-desktop" => (
            "Settings > Developer > Edit config opens %APPDATA%\\Claude\\claude_desktop_config.json. Merge this in, then restart Claude",
            servers("mcpServers", ""),
        ),
        // A question to the user may take most of a minute.
        "codex" => (
            "Add this to %USERPROFILE%\\.codex\\config.toml",
            format!("[mcp_servers.yap]\ncommand = {quoted}\nargs = []\ntool_timeout_sec = 120"),
        ),
        "cursor" => (
            "Merge this into %USERPROFILE%\\.cursor\\mcp.json",
            servers("mcpServers", ""),
        ),
        "vscode" => (
            "Run \"MCP: Open User Configuration\" and merge this in",
            servers("servers", "\"type\": \"stdio\", "),
        ),
        "other" => (
            "For any client that starts local MCP servers over standard input and output",
            servers("mcpServers", ""),
        ),
        _ => return None,
    };
    Some((place.to_owned(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_client_gets_something_that_parses() {
        let path = Path::new(r"C:\Program Files\yap\yap-mcp.exe");
        for client in CLIENTS {
            let (_, text) = snippet(client, path).unwrap();
            assert!(text.contains("yap-mcp.exe"));
            if text.starts_with('{') {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                let server = value.as_object().unwrap().values().next().unwrap()["yap"].clone();
                assert_eq!(server["command"], path.to_str().unwrap());
            }
        }
        assert!(snippet("nonsense", path).is_none());
    }
}

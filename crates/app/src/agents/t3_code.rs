//! T3 Code has no command that adds an MCP server, and its settings file is not for others to
//! write. An agent in it can do that, so the person sends one a request.

use std::path::Path;

use gpui::SharedString;
use url::form_urlencoded::Serializer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub text: SharedString,
    /// Opens a new thread with the text in it. T3 Code does not send it.
    pub link: SharedString,
}

pub fn request(bridge: &Path) -> Option<Request> {
    let server = serde_json::json!({ "command": bridge.to_str()? });
    let text = format!(
        "Add an MCP server to T3 Code for all projects, with your t3_mcp_server_update tool. \
         Its name is \"datawicket\" and this is all of it:\n\n\
         {server}\n\n\
         If there is another one with that name, show it to me and ask before you replace it. \
         Change nothing else. Then tell me to start a new thread to use it."
    );
    let query = Serializer::new(String::new())
        .append_pair("prompt", &text)
        .finish();
    Some(Request {
        text: text.into(),
        link: format!("t3code://new?{query}").into(),
    })
}

#[cfg(test)]
mod tests {
    use url::Url;

    use super::*;

    #[test]
    fn the_link_carries_the_whole_request_for_any_path() {
        for path in [
            "/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp",
            "/Users/zoë/50% off & more #1+1/Data \"Wicket\"?.app/datawicket-mcp",
        ] {
            let Request { text, link } = request(Path::new(path)).unwrap();
            let link = Url::parse(&link).unwrap();
            assert_eq!((link.scheme(), link.host_str()), ("t3code", Some("new")));
            let sent: Vec<_> = link.query_pairs().collect();
            assert_eq!(sent, [("prompt".into(), text.as_str().into())]);

            let server = text.lines().find(|line| line.starts_with('{')).unwrap();
            let server: serde_json::Value = serde_json::from_str(server).unwrap();
            assert_eq!(server, serde_json::json!({ "command": path }));
        }
    }
}

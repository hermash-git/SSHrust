//! A minimal SSHRUST plugin: a counter kept between launches (permission `storage`).
//!
//! SSHRUST sends events, the plugin answers with the page to draw and its requests.
//! See https://github.com/hermash-git/SSHrust/blob/main/docs/plugins.md

use sshrust_plugin_sdk::Plugin;
use sshrust_plugin_sdk::api::{
    ButtonStyle, Event, Permission, Request, Response, TextStyle, UiEvent, View,
};
use sshrust_plugin_sdk::view::{button, card, column, row, text, title};

#[derive(Default)]
pub struct MyPlugin {
    english: bool,
    storage: bool,
    count: u64,
}

impl MyPlugin {
    fn page(&self) -> View {
        let (label, reset) = if self.english {
            ("Counter", "Reset")
        } else {
            ("Compteur", "Remettre à zéro")
        };
        column(vec![card(vec![
            title(label),
            text(self.count.to_string(), TextStyle::Mono),
            row(vec![
                button("plus", "+1", ButtonStyle::Primary),
                button("reset", reset, ButtonStyle::Secondary),
            ]),
        ])])
    }

    fn save(&self) -> Option<Request> {
        self.storage.then(|| Request::StorageSet {
            key: "count".into(),
            value: Some(self.count.to_string()),
        })
    }
}

impl Plugin for MyPlugin {
    fn handle(&mut self, event: Event) -> Response {
        let mut requests = Vec::new();
        match event {
            Event::Init { lang, granted, .. } => {
                self.english = lang != "fr";
                self.storage = granted.contains(&Permission::Storage);
                if self.storage {
                    requests.push(Request::StorageGet {
                        key: "count".into(),
                    });
                }
            }
            Event::Stored { key, value } if key == "count" => {
                self.count = value.and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            Event::Ui(UiEvent::Click { id }) => {
                match id.as_str() {
                    "plus" => self.count += 1,
                    "reset" => self.count = 0,
                    _ => {}
                }
                requests.extend(self.save());
            }
            _ => {}
        }
        Response {
            view: Some(self.page()),
            requests,
            ..Default::default()
        }
    }
}

sshrust_plugin_sdk::plugin!(MyPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_is_saved_only_with_the_storage_permission() {
        let init = |granted| Event::Init {
            api: "0.1".into(),
            lang: "en".into(),
            granted,
            docker_hosts: Vec::new(),
        };
        let click = Event::Ui(UiEvent::Click { id: "plus".into() });

        let mut plugin = MyPlugin::default();
        assert!(plugin.handle(init(vec![])).requests.is_empty());
        assert!(plugin.handle(click.clone()).requests.is_empty());
        assert_eq!(plugin.count, 1);

        let mut plugin = MyPlugin::default();
        assert_eq!(
            plugin
                .handle(init(vec![Permission::Storage]))
                .requests
                .len(),
            1
        );
        assert_eq!(plugin.handle(click).requests.len(), 1);
    }
}

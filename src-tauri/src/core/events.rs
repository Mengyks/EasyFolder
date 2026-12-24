//! In-process DomainEvent bus. Modules subscribe; core publishes (docs/02 §9).

use crate::core::model::{Rect, ToastPayload};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

pub const EVENT_BUS_CAPACITY: usize = 256;

/// Internal domain events published by core after a committed change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DomainEvent {
    FoldersChanged,
    ItemsChanged {
        folder_id: String,
    },
    FolderRenamed {
        folder_id: String,
        name: String,
    },
    FolderDeleted {
        folder_id: String,
    },
    FolderRestored {
        folder_id: String,
    },
    TileMoved {
        folder_id: String,
        monitor_id: String,
        x: f64,
        y: f64,
    },
    IconReady {
        folder_id: String,
        item_id: String,
    },
    ValidityChanged {
        folder_id: String,
        item_ids: Vec<String>,
    },
    SettingsChanged {
        tiles_visible: bool,
        autostart: bool,
    },
    ToastRequested {
        payload: ToastPayload,
        anchor: Option<Rect>,
    },
    PopupSwitchRequested {
        folder_id: String,
    },
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<DomainEvent>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _rx) = broadcast::channel(EVENT_BUS_CAPACITY);
        Self { tx }
    }

    pub fn publish(&self, event: DomainEvent) {
        // No subscribers is not an error.
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DomainEvent> {
        self.tx.subscribe()
    }

    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publish_delivers_to_all_subscribers() {
        let bus = EventBus::new();
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        bus.publish(DomainEvent::FoldersChanged);
        assert_eq!(a.recv().await.unwrap(), DomainEvent::FoldersChanged);
        assert_eq!(b.recv().await.unwrap(), DomainEvent::FoldersChanged);
    }

    #[tokio::test]
    async fn publish_without_subscribers_is_ignored() {
        let bus = EventBus::new();
        bus.publish(DomainEvent::SettingsChanged {
            tiles_visible: false,
            autostart: false,
        });
        let mut rx = bus.subscribe(); // subscription after publish gets nothing
        assert!(rx.try_recv().is_err());
    }
}

//! The bounded event ring a session subscribes to. A subscriber that fell
//! behind the oldest retained event must resynchronize from reads.

use domain::{EventSource, GraphEvent, GraphEventKind, SubscribeResponse};
use std::collections::VecDeque;

pub(crate) struct EventRing {
    events: VecDeque<GraphEvent>,
    capacity: usize,
    next_cursor: u64,
}

impl EventRing {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            events: VecDeque::new(),
            capacity,
            next_cursor: 1,
        }
    }

    pub(crate) fn push(&mut self, source: EventSource, kind: GraphEventKind) {
        self.events.push_back(GraphEvent {
            cursor: self.next_cursor,
            source,
            kind,
        });
        self.next_cursor += 1;
        while self.events.len() > self.capacity {
            self.events.pop_front();
        }
    }

    pub(crate) fn after(&self, after_cursor: u64) -> SubscribeResponse {
        let latest = self.next_cursor - 1;
        let oldest = self
            .events
            .front()
            .map_or(self.next_cursor, |event| event.cursor);
        if after_cursor.saturating_add(1) < oldest {
            return SubscribeResponse {
                events: Vec::new(),
                next_cursor: latest,
                resync_required: true,
            };
        }
        SubscribeResponse {
            events: self
                .events
                .iter()
                .filter(|event| event.cursor > after_cursor)
                .cloned()
                .collect(),
            next_cursor: latest,
            resync_required: false,
        }
    }
}

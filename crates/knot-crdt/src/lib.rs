pub mod board_registry;
pub mod board_room;
pub mod bus;
pub mod bus_mem;
pub mod bus_pg;
pub mod engine;
pub mod gc;
pub mod hydrate;
pub mod move_blocks;
pub mod nesting;
pub mod pending;
pub mod presence;
pub mod protocol;
pub mod registry;
pub mod room;
pub mod snapshot;
pub mod suggestions;
pub mod tasks;
pub mod update_items;
pub mod writer;

pub use board_registry::{BoardAcquireError, BoardRooms};
pub use board_room::{BoardRoom, BoardRoomHandle};
pub use bus::{Bus, BusError, Subscription};
pub use bus_mem::MemBus;
pub use bus_pg::PgBus;
pub use engine::{
    ApplyMeasured, DocHandle, Engine, EngineError, TextMark, TextMarkAttr, YrsEngine,
};
pub use gc::{GcRun, run_once as gc_run_once, spawn as spawn_gc};
pub use hydrate::{Boot, BootError, BootMode, boot};
pub use presence::PRESENCE_MAX_BYTES;
pub use registry::{AcquireError, DRAIN_JOIN_WAIT, Rooms, SHUTDOWN_DRAIN};

/// Called with a page's id after an update applied on this replica is
/// persisted (see [`Rooms::with_local_change_sink`]). Runs on the room
/// actor: it must not block.
pub type LocalChangeSink = std::sync::Arc<dyn Fn(uuid::Uuid) + Send + Sync>;
pub use room::{
    ConnHandle, ConnId, Event, InMsg, JoinState, RevertBase, RevertRefused, Room, RoomHandle,
};
pub use snapshot::{SnapshotPolicy, SnapshotState, SnapshotWriteError, write_snapshot};
pub use suggestions::{ApplySuggestionError, ApplySuggestionRequest, SuggestionKind};
pub use writer::{Applied, PersistJob, WriterDone, WriterEvent, WriterLimits};

#[cfg(test)]
#[path = "../tests/common/fixtures.rs"]
mod test_fixtures;
#[cfg(test)]
mod test_metrics;

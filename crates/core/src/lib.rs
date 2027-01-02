//! Community state that every member must agree on. No networking, storage or MLS code.

pub mod channel;
pub mod header;
pub mod log;
pub mod roster;

pub use channel::{
    Channel, ChannelId, ChannelKeys, ChannelKind, MAX_CHANNEL_NAME, MAX_CHANNELS, is_channel_name,
    is_person_name,
};
pub use header::{
    Change, Header, HeaderId, Later, Leave, MemberId, Moved, Request, SignatureCheck, SignedHeader,
    Step,
};
pub use log::{InsertError, Log, takes_power_from};
pub use roster::{Denied, Rank, Roster};

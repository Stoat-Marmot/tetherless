//! One device's view of its community. The command line and the desktop app both use this.

mod backoff;
pub mod engine;
pub mod names;
pub mod node;
mod order;
pub mod picture;
pub mod show;
pub mod stats;

use tetherless_core::{Denied, InsertError};
use tetherless_store::rusqlite;

pub use engine::{
    Answered, Backup, Contact, Deleted, Engine, Event, ForMe, Item, Late, Message, Move, News,
    Page, Parting, PostId, Stopped, Unused,
};
pub use node::Node;
pub use stats::Stats;
pub use tetherless_store::{Marks, Needs, Profile};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] tetherless_store::Error),
    #[error(transparent)]
    Crypto(#[from] tetherless_crypto::Error),
    #[error("the database failed")]
    Database(#[from] rusqlite::Error),
    #[error("the community log refused a step: {0}")]
    Log(#[from] InsertError),
    #[error("not allowed: {0}")]
    Denied(#[from] Denied),
    #[error(transparent)]
    Net(#[from] tetherless_net::Error),
    #[error("the inviter's app answered, but did not let you in")]
    NotAdmitted,
    #[error("the inviter's app says that this invite was used or cancelled")]
    Refused,
    #[error("the inviter's app did not answer")]
    NoAnswer,
    #[error("the invite has expired")]
    Expired,
    #[error("there is already a channel with this name")]
    NameTaken,
    #[error("a person cannot have this name")]
    BadName,
    #[error("this is not a picture that the app can read")]
    BadPicture,
    #[error("this picture is too large")]
    LargePicture,
    #[error("this channel was deleted")]
    NoChannel,
    #[error("the message you are answering is not here any more")]
    NoMessage,
    #[error("no single member matches that")]
    UnknownPerson,
    #[error("the profile is damaged")]
    Damaged,
    #[error("this profile already belongs to a community")]
    AlreadyInCommunity,
    #[error("you are not in a community")]
    NotMember,
    #[error(
        "you are no longer in this group, so you cannot send messages. You need a new invite to come back"
    )]
    Removed,
    #[error("you left this group. You need a new invite to come back")]
    Left,
    #[error("the owner cannot leave, because nobody else could choose the admins")]
    OwnerStays,
    #[error("only the owner and admins can do this")]
    NotAdmin,
    #[error("nobody new can join this group, because an older version of the app changed it")]
    OldGroup,
    #[error("still catching up with the group, try again shortly")]
    Behind,
    #[error(
        "this profile was replaced with an older copy, so an admin's app must add you back before you can send"
    )]
    OldCopy,
    #[error(
        "this app's keys do not match the member list, so an admin's app must give it new ones before you can send"
    )]
    WrongKeys,
    #[error("this copy of your profile is not in use, because it moved to another PC")]
    Stopped,
    #[error(
        "only the owner or an admin can add you back, and your group has no admin who is staying. Make someone else an admin first"
    )]
    NoAdmin,
    #[error("not connected to a relay yet")]
    Offline,
    #[error("not connected to anyone in the group, so nobody would hear of the change")]
    Alone,
    #[error("the invite is wrong, used or expired")]
    BadInvite,
    #[error(
        "the group was changed by a newer version of the app. Reading still works, but the rest needs an update"
    )]
    NeedsUpdate,
    #[error("your app and theirs have versions that cannot connect. One of you needs to update")]
    OtherVersion,
    #[error("the message is empty or longer than 8 KB (8,192 bytes)")]
    BadLength,
    #[error("received something invalid")]
    BadItem,
    #[error("larger than this version of the app takes")]
    TooLarge,
    #[error("something it depends on has not arrived yet")]
    OutOfOrder,
    #[error("this person has sent too many messages this week")]
    Full,
    #[error("the system could not provide random numbers")]
    Random,
}

impl Error {
    /// True if another copy of the app has this profile open.
    pub fn in_use(&self) -> bool {
        matches!(self, Self::Store(tetherless_store::Error::InUse))
    }

    /// True if the passphrase is wrong, or the profile belongs to another Windows account.
    pub fn is_locked(&self) -> bool {
        matches!(self, Self::Store(tetherless_store::Error::Locked))
    }

    /// True if a change was stopped because the member list and the encryption did not match.
    pub fn is_wrong_members(&self) -> bool {
        matches!(self, Self::Crypto(tetherless_crypto::Error::WrongMembers))
    }

    /// True if this device could not read or save, for example because the disk is full. Whatever
    /// was being handled may be fine.
    pub fn is_storage(&self) -> bool {
        use tetherless_crypto::Error::Storage;
        matches!(
            self,
            Self::Database(_) | Self::Store(_) | Self::Crypto(Storage)
        )
    }
}

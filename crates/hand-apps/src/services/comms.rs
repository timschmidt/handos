//! Messages, the mesh and the telephone. The words are those of
//! `hand-meshcore`'s model, so that its data only needs to be handed over.

use super::{Moment, World};
use hand_ui::{Str, TextBuf};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Net {
    #[default]
    MeshCore,
    Reticulum,
    Sms,
}

/// A line in the inbox.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Chat {
    pub id: u32,
    pub net: Net,
    pub name: Str<32>,
    /// Who wrote the last message: empty for the person the chat is with.
    pub author: Str<32>,
    pub mine: bool,
    /// The start of the last message.
    pub text: Str<64>,
    pub at: Moment,
    pub unread: u32,
    /// The channel behind it, for its details.
    pub channel: Option<u32>,
    /// Somebody whom the owner has never written to or kept. The name is only
    /// what they say of themselves, and may be that of a friend.
    pub stranger: bool,
}

impl Chat {
    /// The end of the key, which stands behind the name if somebody else goes
    /// by the same one.
    #[must_use]
    pub fn key_end(&self) -> Option<&str> {
        let at = self.name.rfind(" …").filter(|_| self.channel.is_none())? + 1;
        self.name.get(at..).filter(|k| k.chars().skip(1).all(|c| c.is_ascii_hexdigit()) && k.len() == "…".len() + 6)
    }
}

/// What became of a message of our own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Waiting,
    Sent,
    /// Passed on, by this repeater if known.
    Relayed(Str<32>),
    Delivered,
    Failed,
}

/// The time by the sender's clock, where it says something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SentTime {
    /// Before another message from there. Somebody may have sent an old one
    /// again.
    Earlier(Moment),
    /// Far in the future: the clock there is wrong.
    Ahead(Moment),
    /// Just another time than the one at which it came.
    At(Moment),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Line {
    /// Empty in a chat between two.
    pub author: Str<32>,
    pub text: Str<240>,
    /// When it came, or was written here.
    pub at: Moment,
    pub sent: Option<SentTime>,
    pub hops: Option<u8>,
    /// Signal in dBm, if heard without a repeater or measured by the last one.
    pub dbm: Option<i16>,
    /// `Some` for messages of our own.
    pub delivery: Option<Delivery>,
}

pub trait Messages {
    fn unread(&self) -> u32;
    /// Who wrote the unread messages.
    fn unread_from(&self) -> Str<48>;
    fn chats(&self) -> usize;
    fn chat_row(&self, i: usize) -> Option<Chat>;
    fn chat(&self, id: u32) -> Option<Chat>;
    /// Where this person is, if they told.
    fn whereabouts(&self, chat: u32) -> Option<World>;
    /// Message `back` before the last one.
    fn message(&self, chat: u32, back: usize) -> Option<Line>;
    /// The text being written; it waits in the chat until it is sent.
    fn draft(&mut self, chat: u32) -> Option<&mut dyn TextBuf>;
    /// Bytes that one message may have.
    fn limit(&self, chat: u32) -> usize;
    fn send(&mut self, chat: u32);
    fn send_position(&mut self, chat: u32);
    fn mark_read(&mut self, chat: u32);
    /// Deletes what was written; the person or the channel stays.
    fn delete_chat(&mut self, chat: u32);
    /// Brings back the conversation or the node that was deleted last. False
    /// if it is too late.
    fn restore_chat(&mut self) -> bool;
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NodeKind {
    #[default]
    Person,
    Repeater,
    Room,
    Sensor,
    Unknown,
}

/// Where somebody is, seen from here.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Away {
    /// They have not said it.
    #[default]
    Untold,
    /// They have, but we do not know where we are.
    Somewhere,
    /// Metres, and degrees from north.
    At(u32, u16),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Node {
    /// It stays the same as long as this node is in the list, and nobody else
    /// gets it.
    pub id: u32,
    /// Only heard: it goes when others need its place.
    pub stranger: bool,
    pub name: Str<32>,
    pub kind: NodeKind,
    pub away: Away,
    /// Minutes since it was heard.
    pub heard: u32,
    /// 1 to 4.
    pub bars: u8,
    pub chat: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Channel {
    pub id: u32,
    pub name: Str<32>,
    pub net: Net,
    /// The key is widely known.
    pub public: bool,
    /// People we gave the key to.
    pub people: u16,
    pub key_bits: u16,
    pub heard: Option<Moment>,
    /// An index into `Strings::notify`.
    pub notify: u8,
    pub share_position: bool,
    pub chat: u32,
}

/// What became of the wish to know the way to a node.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Traced {
    Sent,
    /// No question gets there and back.
    TooFar,
    /// It cannot be sent now.
    No,
}

pub trait MeshNet {
    fn nodes(&self) -> usize;
    /// By the time they were last heard.
    fn node(&self, i: usize) -> Option<Node>;
    fn channels(&self) -> usize;
    fn channel(&self, i: usize) -> Option<Channel>;
    fn channel_by_id(&self, id: u32) -> Option<Channel>;
    fn set_channel(&mut self, id: u32, notify: u8, share_position: bool);
    fn new_key(&mut self, id: u32);
    fn leave(&mut self, id: u32);
    /// Asks which way messages go to this node.
    fn trace(&mut self, i: usize) -> Traced;
    /// It is no stranger any more, and stays.
    fn keep_node(&mut self, id: u32);
    /// Deletes a node and what was written with it. For a moment
    /// [`Messages::restore_chat`] brings it back.
    fn delete_node(&mut self, id: u32);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CallKind {
    #[default]
    Out,
    In,
    Missed,
}

/// A past call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PastCall {
    /// The name, else the number.
    pub who: Str<32>,
    pub number: Str<24>,
    pub kind: CallKind,
    pub minutes: u16,
    pub at: Moment,
}

/// The present call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Call {
    pub who: Str<32>,
    pub number: Str<24>,
    /// `None` while it rings.
    pub seconds: Option<u32>,
    pub muted: bool,
    pub speaker: bool,
}

pub trait Phone {
    fn call(&self) -> Option<Call>;
    fn dial(&mut self, number: &str);
    fn hang_up(&mut self);
    fn set_call(&mut self, muted: bool, speaker: bool);
    /// A tone while a call lasts.
    fn tone(&mut self, key: char);
    fn past_calls(&self) -> usize;
    fn past_call(&self, i: usize) -> Option<PastCall>;
    /// Whose number this is; empty if unknown.
    fn whose(&self, number: &str) -> Str<48>;
}

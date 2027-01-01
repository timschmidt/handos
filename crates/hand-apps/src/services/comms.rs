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
    /// It came with a picture.
    pub picture: bool,
    pub at: Moment,
    pub unread: u32,
    /// The channel behind it, for its details.
    pub channel: Option<u32>,
    /// Somebody whom the owner has never written to or kept. The name is only
    /// what they say of themselves, and may be that of a friend.
    pub stranger: bool,
}

impl Modem {
    /// Its place in `Strings::modem_says`; `None` if there is nothing to say.
    #[must_use]
    pub fn place(self) -> Option<usize> {
        Some(match self {
            Self::Off => 0,
            Self::Starting => 1,
            Self::NoSim => 2,
            Self::Pin(_) => 3,
            Self::Puk(_) => 4,
            Self::BadSim => 5,
            Self::Searching => 6,
            Self::Denied => 7,
            Self::Failed => 8,
            Self::Ready => return None,
        })
    }
}

impl Chat {
    /// There is a message.
    #[must_use]
    pub fn is_used(&self) -> bool {
        self.picture || !self.text.is_empty()
    }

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
    /// The modem has it, or the power went while it had it.
    Sending,
    /// Nobody can say whether it went out. Only the owner sends it again.
    Perhaps,
    /// So many hundredths of a long one have left.
    Going(u8),
    /// Its receiver does not take it.
    Refused,
    /// Its receiver asks for more work than this device does for one message.
    Demanding,
    /// Nobody has confirmed it for so long that it is not sent any more.
    Unanswered,
}

impl Delivery {
    /// Nothing more happens unless the owner sends it again.
    #[must_use]
    pub fn has_failed(self) -> bool {
        matches!(self, Self::Failed | Self::Perhaps | Self::Refused | Self::Demanding | Self::Unanswered)
    }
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
    /// All of it, or the beginning.
    pub text: Str<240>,
    /// If there is more: the bytes of all, and what [`Messages::letter`] knows
    /// it by.
    pub whole: Option<(u16, u32)>,
    /// If there is a picture, the same of it.
    pub picture: Option<(u16, u32)>,
    /// Nobody has written it: this device says what happened here.
    pub aside: bool,
    /// When it came, or was written here.
    pub at: Moment,
    pub sent: Option<SentTime>,
    pub hops: Option<u8>,
    /// Signal in dBm, if heard without a repeater or measured by the last one.
    pub dbm: Option<i16>,
    /// Nobody could check that it comes from whom it says.
    pub unproven: bool,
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
    /// The whole text of a long message, to be read and copied; it takes no change.
    fn letter(&mut self, number: u32) -> Option<&mut dyn TextBuf>;
    /// Writes picture `i`, turned so often, to somebody as a message of its own, as
    /// [`mail_picture`](super::Pictures::mail_picture) shows it. False if it is not ready or could not be kept.
    fn send_picture(&mut self, chat: u32, i: usize, turn: u8) -> bool;
    /// The conversation that it is in, as long as both are there.
    fn letter_chat(&self, number: u32) -> Option<u32>;
    /// The text being written; it waits in the chat until it is sent.
    fn draft(&mut self, chat: u32) -> Option<&mut dyn TextBuf>;
    /// Something here can send what is written there. Where it cannot, there is
    /// no draft either, and nothing is taken.
    fn can_write(&self, chat: u32) -> bool;
    /// Bytes that one message may have.
    fn limit(&self, chat: u32) -> usize;
    fn send(&mut self, chat: u32);
    /// The last message of ours there that did not arrive goes once more, and
    /// is still the same one for its receiver. False if there is none.
    fn send_again(&mut self, chat: u32) -> bool;
    /// Whether [`send_again`](Self::send_again) has something to do.
    fn has_unsent(&self, chat: u32) -> bool;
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
    pub net: Net,
    /// Only heard: it goes when others need its place.
    pub stranger: bool,
    pub name: Str<32>,
    pub kind: NodeKind,
    pub away: Away,
    /// Minutes since it was heard, if it ever was.
    pub heard: Option<u32>,
    /// How many pass on what it sends, where nobody hears it by radio.
    pub hops: Option<u8>,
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

/// This build has the pages for a LoRa radio that sends. Whether there is one, `Feature::Pref(Pref::Region)` tells.
pub const MESH_SENDS: bool = cfg!(feature = "mesh-sends");

/// How the radio of the mesh is set, and what the law leaves it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Air {
    pub khz: u32,
    /// The most that may leave this device, in dBm.
    pub dbm: i8,
    /// Thousandths of each hour that may be used for sending. 1000 is no limit.
    pub share: u16,
}

/// Whether a room or repeater knows us.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Login {
    #[default]
    No,
    /// It is being asked.
    Asking,
    /// Wrong passwords are never answered, so nobody can say why.
    NoAnswer,
    In,
    /// As somebody who may change it.
    Admin,
}

/// What a repeater says of itself.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NodeStatus {
    pub millivolts: u16,
    /// Minutes since it was started.
    pub up: u32,
    pub received: u32,
    pub sent: u32,
}

/// What a question about the way has come to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Quest {
    #[default]
    None,
    Runs,
    NoAnswer,
    Done,
}

/// The way to a node of the mesh.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Way {
    /// So many pass on what goes there; `None` if no way is known, and everybody passes it on.
    pub hops: Option<u8>,
    /// Their names, or the beginnings of their keys.
    pub via: Str<96>,
    pub login: Login,
    pub search: Quest,
    pub trace: Quest,
    pub status: Option<NodeStatus>,
}

/// What came of a link or a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Added {
    /// A channel, by its [`Channel::id`].
    Channel(u32),
    /// Somebody, by their [`Node::id`].
    Node(u32),
    /// It is none.
    Bad,
    /// There is no room for more.
    Full,
}

pub trait MeshNet {
    /// How the radio is set. `None` if it must not send: no region is chosen, or only to receive.
    fn air(&self) -> Option<Air> {
        None
    }
    /// The networks of a region, by their names.
    fn preset(&self, _region: i32, _i: usize) -> Option<&'static str> {
        None
    }
    /// Tells everybody that we are here. False if that cannot be sent now.
    fn introduce(&mut self) -> bool {
        false
    }
    /// A link by which others add us. Empty if nobody is there yet.
    fn my_link(&self) -> Str<224> {
        Str::new()
    }
    /// A new channel with a key that nobody has. `None` if there is no room for one more.
    fn make_channel(&mut self, _name: &str) -> Option<u32> {
        None
    }
    /// Takes a link, the digits of a key, or "#name", whose key is made of the name.
    fn add_by_text(&mut self, _text: &str, _name: &str) -> Added {
        Added::Bad
    }
    /// A link by which others join.
    fn invitation(&self, _channel: u32) -> Str<224> {
        Str::new()
    }
    /// Draws a link as a code to scan.
    fn link_code(&self, _link: &str, _draw: &mut dyn FnMut(&hand_qr::Code<'_>)) {}
    /// What is known of the way to this node.
    fn way(&self, _node: u32) -> Option<Way> {
        None
    }
    /// Who passed on the last trace to this node and back, and how well each heard the one before, in quarters of a
    /// decibel.
    fn trace_step(&self, _node: u32, _i: usize) -> Option<(Str<32>, i8)> {
        None
    }
    /// Asks a room or a repeater to let us in. False if it cannot be sent now.
    fn log_in(&mut self, _node: u32, _password: &str) -> bool {
        false
    }
    /// Asks a repeater how it is, or for the best way to somebody.
    fn ask_status(&mut self, _node: u32) -> bool {
        false
    }
    fn find_way(&mut self, _node: u32) -> bool {
        false
    }
    /// The next message goes to everybody, and finds a new way.
    fn forget_way(&mut self, _node: u32) {}
    fn nodes(&self) -> usize;
    /// Minutes that the radio has listened without a break, if it does.
    fn listening(&self) -> Option<u32>;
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

/// The connection to the server of the Reticulum network.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PostWay {
    #[default]
    Off,
    /// There is no Wi-Fi.
    Offline,
    /// Only the tunnel could lead there, and it does not.
    Blocked,
    Connecting,
    /// The server does not answer. It is tried again.
    Failed,
    Open,
}

/// Whether the others have heard of us.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PostSaid {
    #[default]
    Nothing,
    /// It is being made, or waits for the connection.
    Soon,
    /// So many minutes ago.
    Ago(u32),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PostState {
    /// The messages can be read: not before the first unlocking.
    pub open: bool,
    /// Empty until the owner has entered one.
    pub server: Str<64>,
    pub port: u16,
    /// The owner wants the connection.
    pub on: bool,
    /// Tell the others of us at each connection.
    pub by_itself: bool,
    /// Take messages of people whom the owner does not know.
    pub strangers: bool,
    /// Ours, 32 hexadecimal digits. Empty until the owner has made one.
    pub address: Str<32>,
    /// The name that the others hear.
    pub name: Str<32>,
    pub way: PostWay,
    pub said: PostSaid,
}

/// Messages by Reticulum, over the Wi-Fi.
pub trait Post {
    fn post(&self) -> PostState;
    fn set_server(&mut self, server: &str, port: u16);
    fn set_post(&mut self, on: bool, by_itself: bool, strangers: bool);
    /// Makes an address of our own, if there is none.
    fn make_identity(&mut self);
    /// Deletes it for good. The conversations stay.
    fn forget_identity(&mut self);
    /// Tells everybody who we are, as soon as that can be.
    fn announce(&mut self);
    /// The conversation with this address, by a name that the owner gives.
    fn write_to(&mut self, address: &str, name: &str) -> Option<u32>;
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
    /// They call us.
    pub incoming: bool,
    pub muted: bool,
    pub speaker: bool,
}

/// How far the modem is. The numbers of those without a value are places in `Strings::modem_says`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Modem {
    #[default]
    Off,
    Starting,
    NoSim,
    /// It wants its PIN. So many tries are left, if the card says it.
    Pin(Option<u8>),
    /// It is blocked, and wants its PUK.
    Puk(Option<u8>),
    BadSim,
    Searching,
    /// The network does not want this SIM card.
    Denied,
    /// The modem does not answer.
    Failed,
    Ready,
}

pub trait Phone {
    fn modem(&self) -> Modem {
        Modem::Ready
    }
    /// 0 to 4.
    fn cell_bars(&self) -> u8 {
        3
    }
    /// Tries this PIN once; with a PUK it becomes the new one.
    fn open_sim(&mut self, _puk: &str, _pin: &str) {}
    fn answer(&mut self) {}
    /// Calls that nobody took since the list was last looked at.
    fn missed_calls(&self) -> u32 {
        0
    }
    fn see_missed(&mut self) {}
    /// The conversation with this number, for text messages.
    fn text_to(&mut self, _number: &str) -> Option<u32> {
        None
    }
    /// Whom a conversation is with; empty where it has no number.
    fn number_of(&self, _chat: u32) -> Str<24> {
        Str::new()
    }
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

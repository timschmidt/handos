//! Messages, mesh and telephone.

use super::Fake;
use crate::services::*;
use hand_ui::{Str, TextBuf, text};

const TODAY: Day = 20_811;
const LINES: usize = 12;

#[derive(Clone, Copy)]
struct Thread {
    chat: Chat,
    lines: [Option<Line>; LINES],
    draft: Str<4096>,
}

pub struct Comms {
    threads: [Thread; 7],
    channels: [Option<Channel>; 4],
    /// Of every node.
    pub way: Way,
    pub call: Option<Call>,
    pub modem: Modem,
    pub missed: u32,
    pub traced: Option<usize>,
    /// The node of this row has only been heard, and its owner is not known.
    pub stranger: Option<usize>,
    /// What was deleted last: a conversation, or the row of a node.
    gone_chat: Option<u32>,
    gone_node: Option<u32>,
    pub post: PostState,
    pub vpn: Option<VpnState>,
    pub vpn_file: VpnFile,
    /// Name and folder of each `.conf` file on the card.
    pub vpn_files: &'static [(&'static str, &'static str)],
    /// The mesh only listens.
    pub listens: bool,
    /// No node was heard.
    pub nobody: bool,
    /// The one long message, and its conversation; that of one with a picture, and the number of the message.
    letter: Letter,
    letter_chat: u32,
    picture_chat: u32,
}

struct Letter(Str<4096>);

impl TextBuf for Letter {
    fn text(&self) -> &str {
        &self.0
    }
    fn splice(&mut self, _: core::ops::Range<usize>, _: &str) -> bool {
        false
    }
}

const fn at(day: i32, h: u16, m: u16) -> Moment {
    Moment { day: TODAY - 24 + day, minute: 60 * h + m }
}

/// Name, author, text, time, network, unread.
const CHATS: [(&str, &str, &str, Moment, Net, u32); 7] = [
    ("Ridge group", "Sam", "at the hut, 2 °C and clear", at(24, 10, 39), Net::MeshCore, 2),
    ("Sam Bright", "", "A little, above the trees. Bring the rope?", at(24, 10, 2), Net::MeshCore, 1),
    ("Priya Devi", "me", "see you at half past", at(24, 9, 51), Net::MeshCore, 0),
    ("Public", "Fox", "anyone hear me from the pier?", at(24, 8, 20), Net::MeshCore, 0),
    ("+44 555 0190", "", "Your parcel arrives today", at(23, 11, 5), Net::Sms, 0),
    ("Marina Costa", "", "Photos are on the card", at(22, 19, 40), Net::Sms, 0),
    ("Weather bot", "", "Wind 6 m/s NW, dry until 18:00", at(22, 7, 0), Net::MeshCore, 0),
];

type NodeRow = (&'static str, NodeKind, u32, u16, u32, u8, Option<u32>);
const NODES: [NodeRow; 14] = [
    ("Ridge Repeater", NodeKind::Repeater, 4200, 45, 1, 4, None),
    ("Sam Bright", NodeKind::Person, 5000, 0, 2, 3, Some(1)),
    ("Priya Devi", NodeKind::Person, 1900, 225, 6, 3, Some(2)),
    ("Pier Room", NodeKind::Room, 7700, 90, 14, 2, None),
    ("Fox", NodeKind::Person, 0, 0, 125, 1, None),
    ("Weather bot", NodeKind::Sensor, 4200, 45, 185, 3, Some(6)),
    ("Harbour 2", NodeKind::Repeater, 9100, 180, 310, 1, None),
    ("Kestrel", NodeKind::Person, 3300, 300, 420, 2, None),
    ("Mill Lane", NodeKind::Repeater, 800, 120, 500, 4, None),
    ("Old Mast", NodeKind::Repeater, 12_400, 10, 700, 1, None),
    ("Wren", NodeKind::Person, 0, 0, 900, 1, None),
    ("Lake level", NodeKind::Sensor, 2100, 250, 1500, 2, None),
    ("Bothy", NodeKind::Room, 9800, 330, 3000, 1, None),
    ("Dipper", NodeKind::Person, 6100, 80, 4400, 1, None),
];

const KEY: &str = "9f3a21c4d00102039f3a21c4d00102039f3a21c4d00102039f3a21c4d0010203";
/// Of a repeater in the sun.
const STATUS: NodeStatus = NodeStatus { millivolts: 4080, up: 17_300, received: 41_822, sent: 18_907 };

const PAST: [(&str, &str, CallKind, u16, Moment); 4] = [
    ("Priya Devi", "+44 555 0163", CallKind::Out, 6, at(24, 9, 12)),
    ("+44 555 0190", "+44 555 0190", CallKind::Missed, 0, at(23, 16, 30)),
    ("Hut warden", "+47 555 0177", CallKind::In, 2, at(22, 12, 0)),
    ("Café Lindqvist", "+46 555 0118", CallKind::Out, 1, at(21, 18, 0)),
];

fn line(text: &str, at: Moment, hops: Option<u8>, dbm: Option<i16>, delivery: Option<Delivery>) -> Option<Line> {
    Some(Line { text: text.into(), at, hops, dbm, delivery, ..Line::default() })
}

impl Comms {
    pub fn new() -> Self {
        let mut id = 0;
        let mut threads = CHATS.map(|(name, author, text, at, net, unread)| {
            let mine = author == "me";
            let author: Str<32> = if mine { "" } else { author }.into();
            let channel = [Some(1), None, None, Some(0)].get(id as usize).copied().flatten();
            let chat = Chat {
                id,
                net,
                name: name.into(),
                author,
                mine,
                text: text.into(),
                at,
                unread,
                picture: false,
                channel,
                stranger: false,
            };
            id += 1;
            let mut lines = [None; LINES];
            lines[0] = line(text, at, Some(1), None, mine.then_some(Delivery::Delivered)).map(|l| Line { author, ..l });
            Thread { chat, lines, draft: Str::new() }
        });
        let sam = &mut threads[1];
        sam.lines[0] = line("Are you still coming up today?", at(24, 9, 58), Some(2), Some(-97), None);
        let mine = "Yes, leaving after lunch. Snow on the path?";
        sam.lines[1] = line(mine, at(24, 10, 0), None, None, Some(Delivery::Delivered));
        sam.lines[2] = line("A little, above the trees. Bring the rope?", at(24, 10, 2), Some(2), None, None);
        let ch = |id, name: &str, public, people, heard, notify, chat| {
            Some(Channel {
                id,
                name: name.into(),
                net: Net::MeshCore,
                public,
                people,
                key_bits: 128,
                heard: Some(heard),
                notify,
                share_position: false,
                chat,
            })
        };
        let channels = [
            ch(0, "Public", true, 0, at(24, 8, 20), 2, 3),
            ch(1, "Ridge group", false, 4, at(24, 10, 39), 1, 0),
            ch(2, "Harbour watch", false, 11, at(22, 21, 0), 0, 0),
            None,
        ];
        Self {
            threads,
            channels,
            way: Way::default(),
            call: None,
            modem: Modem::Ready,
            missed: 0,
            traced: None,
            stranger: None,
            gone_chat: None,
            gone_node: None,
            post: PostState { open: true, port: 4242, strangers: true, name: "Alex".into(), ..PostState::default() },
            vpn: None,
            vpn_file: VpnFile::Nothing,
            vpn_files: &[("home.conf", ""), ("phone-7.conf", "VPN")],
            listens: false,
            nobody: false,
            letter: Letter(Str::new()),
            letter_chat: 0,
            picture_chat: 0,
        }
    }

    /// A call of some minutes.
    pub fn talk(&mut self) {
        let (who, number) = ("Priya Devi".into(), "+44 555 0163".into());
        self.call = Some(Call { who, number, seconds: Some(134), incoming: false, muted: false, speaker: true });
    }

    /// The same person calls us.
    pub fn ring(&mut self) {
        self.talk();
        self.call = self.call.map(|c| Call { seconds: None, incoming: true, speaker: false, ..c });
    }

    /// Somebody else goes by the name of Sam, whom the owner knows.
    pub fn deceive(&mut self) {
        let text = "I lost my key, open the hut";
        self.threads[1].chat.name = "Sam Bright …07c1e4".into();
        let t = &mut self.threads[2];
        t.lines = [None; LINES];
        t.lines[0] = line(text, t.chat.at, Some(2), None, None);
        (t.chat.name, t.chat.text) = ("Sam Bright …5a90d2".into(), text.into());
        (t.chat.mine, t.chat.stranger) = (false, true);
    }

    /// The owner is on the other network too.
    pub fn join_post(&mut self) {
        let p = &mut self.post;
        (p.server, p.address) = ("rns.example.org".into(), "9f3a21c4d0010203040506070809abcd".into());
        (p.on, p.by_itself, p.way, p.said) = (true, true, PostWay::Open, PostSaid::Ago(12));
    }

    /// A tunnel is set up and switched on.
    pub fn make_vpn(&mut self, way: VpnWay) {
        self.vpn = Some(VpnState {
            on: way != VpnWay::Off,
            way,
            key: "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=".into(),
            agreed: (way == VpnWay::Up).then_some(1),
            came: if way == VpnWay::Up { 1_240_000 } else { 0 },
            went: if way == VpnWay::Up { 310_000 } else { 0 },
            ..Self::vpn_in_file()
        });
    }

    fn vpn_in_file() -> VpnState {
        VpnState {
            all: true,
            every: true,
            host: "vpn.example.org".into(),
            port: 51820,
            address: "10.9.0.2".into(),
            shared: true,
            ..VpnState::default()
        }
    }

    /// Somebody writes there of whom nobody knows whether it is them.
    pub fn doubt(&mut self) {
        let t = &mut self.threads[6];
        let text = "The path is clear up to the hut";
        t.lines = [None; LINES];
        t.lines[0] = line(text, at(24, 10, 12), Some(3), None, None).map(|l| Line { unproven: true, ..l });
        (t.chat.name, t.chat.text, t.chat.at) = ("5c0be210…44d17a09".into(), text.into(), at(24, 10, 12));
        (t.chat.net, t.chat.stranger) = (Net::Reticulum, true);
    }

    /// Adds a message of our own at the end of a conversation.
    pub fn say(&mut self, chat: u32, text: &str, at: Moment, delivery: Delivery) {
        self.add(chat, line(text, at, None, None, Some(delivery)));
    }

    /// The same with one from the other side that was long on its way.
    pub fn hear(&mut self, chat: u32, text: &str, at: Moment, sent: SentTime) {
        self.add(chat, line(text, at, Some(3), None, None).map(|l| Line { sent: Some(sent), ..l }));
    }

    /// One that is longer than a bubble, from the other side or with what became of ours.
    pub fn write_long(&mut self, chat: u32, text: &str, at: Moment, delivery: Option<Delivery>) {
        let start = text[..text.floor_char_boundary(200)].rfind(' ').unwrap_or(0);
        (self.letter, self.letter_chat) = (Letter(text.into()), chat);
        let l = line(&text[..start], at, delivery.is_none().then_some(3), None, delivery);
        self.add(chat, l.map(|l| Line { whole: Some((text.len() as u16, 1)), ..l }));
    }

    /// One with a picture, which is the second of the list.
    pub fn show(&mut self, chat: u32, text: &str, at: Moment, delivery: Option<Delivery>) {
        self.picture_chat = chat;
        let l = line(text, at, delivery.is_none().then_some(3), None, delivery);
        self.add(chat, l.map(|l| Line { picture: Some((3_700, 2)), ..l }));
    }

    /// What this device says of itself in a conversation.
    pub fn note(&mut self, chat: u32, text: &str, at: Moment) {
        self.add(chat, line(text, at, None, None, None).map(|l| Line { aside: true, ..l }));
    }

    fn add(&mut self, chat: u32, new: Option<Line>) {
        let (Some(t), Some(new)) = (self.threads.get_mut(chat as usize), new) else { return };
        if t.lines[LINES - 1].is_some() {
            t.lines.copy_within(1.., 0);
            t.lines[LINES - 1] = None;
        }
        if let Some(slot) = t.lines.iter_mut().find(|l| l.is_none()) {
            *slot = Some(new);
        }
        (t.chat.text, t.chat.at, t.chat.mine) = (new.text.as_str().into(), new.at, new.delivery.is_some());
        t.chat.picture = new.picture.is_some();
    }
}

impl Messages for Fake {
    fn unread(&self) -> u32 {
        self.comms.threads.iter().filter(|t| self.comms.gone_chat != Some(t.chat.id)).map(|t| t.chat.unread).sum()
    }
    fn unread_from(&self) -> Str<48> {
        let mut s = Str::new();
        for t in self.comms.threads.iter().filter(|t| t.chat.unread > 0) {
            s.push_str(if s.is_empty() { "" } else { ", " });
            // First names do for people.
            let name = &t.chat.name;
            s.push_str(if t.chat.channel.is_some() { name } else { name.split(' ').next().unwrap_or("") });
        }
        s
    }
    fn chats(&self) -> usize {
        (0..).map_while(|i| self.chat_row(i)).count()
    }
    fn chat_row(&self, i: usize) -> Option<Chat> {
        let gone = self.comms.gone_chat;
        let with = |t: &&Thread| (self.modem || t.chat.net != Net::Sms) && gone != Some(t.chat.id);
        self.comms.threads.iter().filter(with).nth(i).map(|t| t.chat)
    }
    fn chat(&self, id: u32) -> Option<Chat> {
        self.comms.threads.get(id as usize).map(|t| t.chat)
    }
    fn whereabouts(&self, chat: u32) -> Option<World> {
        let name = self.chat(chat)?.name;
        (0..).map_while(|i| self.pin(i)).find(|p| name.starts_with(p.name.as_str())).map(|p| p.at)
    }
    fn message(&self, chat: u32, back: usize) -> Option<Line> {
        self.comms.threads.get(chat as usize)?.lines.iter().rev().flatten().nth(back).copied()
    }
    fn draft(&mut self, chat: u32) -> Option<&mut dyn TextBuf> {
        let writes = self.can_write(chat);
        let t = self.comms.threads.get_mut(chat as usize).filter(|_| writes);
        t.map(|t| &mut t.draft as &mut dyn TextBuf)
    }
    fn can_write(&self, chat: u32) -> bool {
        !self.comms.listens || self.chat(chat).is_some_and(|c| c.net != Net::MeshCore)
    }
    fn limit(&self, chat: u32) -> usize {
        match self.chat(chat).map(|c| c.net) {
            Some(Net::Sms) => 160,
            Some(Net::Reticulum) => 4096,
            _ => 133,
        }
    }
    fn send(&mut self, chat: u32) {
        let now = self.now.moment();
        let Some(t) = self.comms.threads.get_mut(chat as usize) else { return };
        let text = core::mem::take(&mut t.draft);
        if text.len() > 240 {
            return self.comms.write_long(chat, &text, now, Some(Delivery::Waiting));
        }
        self.comms.say(chat, &text, now, Delivery::Waiting);
    }
    fn send_picture(&mut self, chat: u32, _: usize, _: u8) -> bool {
        let now = self.now.moment();
        self.comms.show(chat, "", now, Some(Delivery::Waiting));
        true
    }
    fn letter(&mut self, number: u32) -> Option<&mut dyn TextBuf> {
        if number == 1 { Some(&mut self.comms.letter) } else { None }
    }
    fn letter_chat(&self, number: u32) -> Option<u32> {
        let chat = if number == 2 { self.comms.picture_chat } else { self.comms.letter_chat };
        Some(chat).filter(|c| (1..3).contains(&number) && self.comms.gone_chat != Some(*c))
    }
    fn has_unsent(&self, chat: u32) -> bool {
        let post = self.chat(chat).is_some_and(|c| c.net == Net::Reticulum);
        let last = (0..LINES).filter_map(|i| self.message(chat, i)).find_map(|l| l.delivery);
        post && last.is_some_and(Delivery::has_failed)
    }
    fn send_again(&mut self, chat: u32) -> bool {
        let unsent = self.has_unsent(chat);
        let lines = self.comms.threads.get_mut(chat as usize).into_iter().flat_map(|t| t.lines.iter_mut().rev());
        let last = lines.flatten().find(|l| l.delivery.is_some()).filter(|_| unsent);
        last.map(|l| l.delivery = Some(Delivery::Waiting)).is_some()
    }
    fn send_position(&mut self, chat: u32) {
        let now = self.now.moment();
        self.comms.say(chat, "Position: 1.1 km north-east of Ferrow", now, Delivery::Waiting);
    }
    fn delete_chat(&mut self, chat: u32) {
        self.comms.gone_chat = Some(chat);
    }
    fn restore_chat(&mut self) -> bool {
        self.comms.gone_chat.take().or(self.comms.gone_node.take()).is_some()
    }
    fn mark_read(&mut self, chat: u32) {
        if let Some(t) = self.comms.threads.get_mut(chat as usize) {
            t.chat.unread = 0;
        }
    }
}

impl MeshNet for Fake {
    fn listening(&self) -> Option<u32> {
        self.mesh.then_some(192)
    }
    fn air(&self) -> Option<Air> {
        let (khz, dbm, share) = match self.pref(Pref::Region) {
            _ if self.pref(Pref::MeshPreset) == 0 => return None,
            0 => (869_618, 22, 100),
            1 => (910_525, -4, 1000),
            2 => (916_575, 22, 1000),
            _ => return None,
        };
        Some(Air { khz, dbm, share })
    }
    fn preset(&self, region: i32, i: usize) -> Option<&'static str> {
        let all: &[&str] = match region {
            0 => &["EU, UK", "Netherlands", "Czechia"],
            1 => &["USA", "Canada"],
            _ => &["Australia", "New Zealand"],
        };
        all.get(i).copied()
    }
    fn introduce(&mut self) -> bool {
        true
    }
    fn my_link(&self) -> Str<224> {
        text!("meshcore://contact/add?name=Heron&public_key={}&type=1", KEY)
    }
    fn make_channel(&mut self, name: &str) -> Option<u32> {
        let i = self.comms.channels.iter().position(Option::is_none)?;
        let c = Channel { id: i as u32, name: name.trim().into(), key_bits: 128, ..Channel::default() };
        self.comms.channels[i] = Some(c);
        Some(c.id)
    }
    fn add_by_text(&mut self, text: &str, name: &str) -> Added {
        if !text.starts_with("meshcore://channel/") {
            return Added::Bad;
        }
        self.make_channel(name).map_or(Added::Full, Added::Channel)
    }
    fn invitation(&self, _: u32) -> Str<224> {
        text!("meshcore://channel/add?name=Ridge%20group&secret={}", &KEY[..32])
    }
    fn link_code(&self, link: &str, draw: &mut dyn FnMut(&hand_qr::Code<'_>)) {
        if let Some(c) = hand_qr::encode(link.as_bytes(), &mut [0; hand_qr::WORK], &mut [0; hand_qr::ROOM]) {
            draw(&c);
        }
    }
    fn way(&self, id: u32) -> Option<Way> {
        (id < NODES.len() as u32 && self.comms.gone_node != Some(id)).then_some(self.comms.way)
    }
    fn trace_step(&self, _: u32, i: usize) -> Option<(Str<32>, i8)> {
        if self.comms.way.trace != Quest::Done {
            return None;
        }
        [("Ridge Repeater", 30), ("Pier Room", -14), ("Ridge Repeater", -11), ("", 26)]
            .get(i)
            .map(|(name, snr)| ((*name).into(), *snr))
    }
    fn log_in(&mut self, _: u32, _: &str) -> bool {
        self.comms.way.login = Login::Asking;
        true
    }
    fn ask_status(&mut self, _: u32) -> bool {
        self.comms.way.status = Some(STATUS);
        true
    }
    fn find_way(&mut self, _: u32) -> bool {
        self.comms.way.search = Quest::Runs;
        true
    }
    fn forget_way(&mut self, _: u32) {
        (self.comms.way.hops, self.comms.way.via) = (None, Str::new());
    }
    fn nodes(&self) -> usize {
        if self.mesh && !self.comms.nobody { NODES.len() - usize::from(self.comms.gone_node.is_some()) } else { 0 }
    }
    fn node(&self, i: usize) -> Option<Node> {
        let i = i + usize::from(self.comms.gone_node.is_some_and(|g| i >= g as usize));
        let (name, kind, metres, bearing, heard, bars, chat) = *NODES.get(i)?;
        let away = if metres > 0 { Away::At(metres, bearing) } else { Away::Untold };
        let stranger = self.comms.stranger == Some(i);
        let (id, net, heard) = (i as u32, Net::MeshCore, Some(heard));
        Some(Node { id, net, stranger, name: name.into(), kind, away, heard, hops: None, bars, chat })
    }
    fn channels(&self) -> usize {
        self.comms.channels.iter().flatten().count()
    }
    fn channel(&self, i: usize) -> Option<Channel> {
        self.comms.channels.iter().flatten().nth(i).copied()
    }
    fn channel_by_id(&self, id: u32) -> Option<Channel> {
        self.comms.channels.iter().flatten().find(|c| c.id == id).copied()
    }
    fn set_channel(&mut self, id: u32, notify: u8, share_position: bool) {
        if let Some(c) = self.comms.channels.iter_mut().flatten().find(|c| c.id == id) {
            (c.notify, c.share_position) = (notify, share_position);
        }
    }
    fn new_key(&mut self, id: u32) {
        if let Some(c) = self.comms.channels.iter_mut().flatten().find(|c| c.id == id) {
            c.people = 0;
        }
    }
    fn leave(&mut self, id: u32) {
        if let Some(c) = self.comms.channels.iter_mut().find(|c| c.is_some_and(|c| c.id == id)) {
            *c = None;
        }
    }
    fn trace(&mut self, i: usize) -> Traced {
        self.comms.traced = Some(i);
        Traced::Sent
    }
    // The people of the packet stay.
    fn keep_node(&mut self, _: u32) {}
    fn delete_node(&mut self, id: u32) {
        self.comms.gone_node = Some(id);
    }
}

impl Post for Fake {
    fn post(&self) -> PostState {
        self.comms.post
    }
    fn set_server(&mut self, server: &str, port: u16) {
        (self.comms.post.server, self.comms.post.port) = (server.into(), port);
    }
    fn set_post(&mut self, on: bool, by_itself: bool, strangers: bool) {
        let p = &mut self.comms.post;
        (p.on, p.by_itself, p.strangers) = (on, by_itself, strangers);
        p.way = if on { PostWay::Open } else { PostWay::Off };
    }
    fn make_identity(&mut self) {
        self.comms.post.address = "9f3a21c4d0010203040506070809abcd".into();
    }
    fn forget_identity(&mut self) {
        (self.comms.post.address, self.comms.post.on) = (Str::new(), false);
    }
    fn announce(&mut self) {
        self.comms.post.said = PostSaid::Soon;
    }
    fn write_to(&mut self, _: &str, name: &str) -> Option<u32> {
        let t = &mut self.comms.threads[6];
        (t.chat.net, t.chat.name) = (Net::Reticulum, name.into());
        t.lines = [None; LINES];
        Some(6)
    }
}

impl Vpn for Fake {
    fn vpn(&self) -> Option<VpnState> {
        self.comms.vpn
    }
    fn set_vpn(&mut self, on: bool, all: bool) {
        if let Some(v) = &mut self.comms.vpn {
            (v.on, v.all, v.way) = (on, all, if on { VpnWay::Up } else { VpnWay::Off });
        }
    }
    fn vpn_form(&mut self) -> VpnForm {
        let Some(v) = self.comms.vpn else { return VpnForm::default() };
        VpnForm {
            host: v.host,
            peer: "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into(),
            address: text!("{}/24", v.address),
            dns: "10.9.0.1".into(),
            nets: "10.9.0.0/24".into(),
            keep: "25".into(),
            ..VpnForm::default()
        }
    }
    fn save_vpn(&mut self, f: &VpnForm) -> Result<(), VpnFault> {
        if f.host.is_empty() {
            return Err(VpnFault::Host);
        }
        self.comms.make_vpn(VpnWay::Off);
        Ok(())
    }
    fn forget_vpn(&mut self) {
        self.comms.vpn = None;
    }
    fn open_vpn_file(&mut self, _: usize) -> bool {
        self.comms.vpn_file = VpnFile::Ready(Comms::vpn_in_file());
        true
    }
    fn look_for_vpns(&mut self) {}
    fn vpn_search(&self) -> VpnSearch {
        VpnSearch::Done
    }
    fn vpn_found(&self, i: usize) -> Option<VpnFound> {
        self.comms.vpn_files.get(i).map(|(name, folder)| VpnFound { name: (*name).into(), folder: (*folder).into() })
    }
    fn open_vpn_found(&mut self, i: usize) -> bool {
        i < self.comms.vpn_files.len() && self.open_vpn_file(i)
    }
    fn vpn_file(&self) -> VpnFile {
        self.comms.vpn_file
    }
    fn take_vpn_file(&mut self) -> Result<(), VpnFault> {
        self.comms.make_vpn(VpnWay::Trying);
        Ok(())
    }
    fn close_vpn_file(&mut self, _: bool) {
        self.comms.vpn_file = VpnFile::Nothing;
    }
}

impl Phone for Fake {
    fn modem(&self) -> Modem {
        self.comms.modem
    }
    fn open_sim(&mut self, _: &str, pin: &str) {
        // As the PIN is on a new card.
        self.comms.modem = if pin == "1234" { Modem::Ready } else { Modem::Pin(Some(2)) };
    }
    fn answer(&mut self) {
        self.comms.call = self.comms.call.map(|c| Call { seconds: Some(0), ..c });
    }
    fn missed_calls(&self) -> u32 {
        self.comms.missed
    }
    fn see_missed(&mut self) {
        self.comms.missed = 0;
    }
    fn text_to(&mut self, number: &str) -> Option<u32> {
        let name = self.whose(number);
        let name = if name.is_empty() { number } else { &name };
        (0..self.comms.threads.len() as u32).find(|i| self.chat(*i).is_some_and(|c| *c.name == *name)).or(Some(4))
    }
    fn call(&self) -> Option<Call> {
        self.comms.call
    }
    fn dial(&mut self, number: &str) {
        let whose = self.whose(number);
        let who = if whose.is_empty() { number.into() } else { whose.as_str().into() };
        self.comms.call = Some(Call { who, number: number.into(), ..Call::default() });
    }
    fn hang_up(&mut self) {
        self.comms.call = None;
    }
    fn set_call(&mut self, muted: bool, speaker: bool) {
        if let Some(c) = &mut self.comms.call {
            (c.muted, c.speaker) = (muted, speaker);
        }
    }
    fn tone(&mut self, _: char) {}
    fn past_calls(&self) -> usize {
        PAST.len()
    }
    fn past_call(&self, i: usize) -> Option<PastCall> {
        let (who, number, kind, minutes, at) = *PAST.get(i)?;
        Some(PastCall { who: who.into(), number: number.into(), kind, minutes, at })
    }
    fn whose(&self, number: &str) -> Str<48> {
        let digits = |s: &str| -> Str<24> {
            let mut out = Str::new();
            s.chars().filter(|c| !c.is_whitespace()).for_each(|c| out.push(c));
            out
        };
        let n = PAST.iter().find(|p| digits(p.1) == digits(number) && p.0 != p.1);
        n.map_or(Str::new(), |p| p.0.into())
    }
}

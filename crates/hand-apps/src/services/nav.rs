//! Position, maps and tracks. Places are positions in the square of
//! [`hand_map::geo`], whose whole numbers are cheap to draw with.

use super::{Day, Listing, Moment};
pub use hand_map::format::LatLon;
pub use hand_map::geo::World;
use hand_ui::Str;

/// Words in a map picture: 256 × 256 pixels, the top bit of a word is its
/// leftmost pixel, 1 is black.
pub const MAP_WORDS: usize = 256 * 256 / 32;

/// The part of the world that a map shows, in pixels of its zoom level.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MapView {
    pub zoom: u8,
    /// Left top corner.
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Names in large letters.
    pub large: bool,
}

/// Where we are.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fix {
    pub at: LatLon,
    /// Metres.
    pub accuracy: u32,
    pub height: Option<i32>,
    /// Tenths of a kilometre per hour.
    pub speed: u16,
    /// Degrees from north, while moving.
    pub course: Option<u16>,
    pub satellites: u8,
    /// Seconds that it took.
    pub took: u16,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Satellite {
    /// As on its page: GLONASS from 65, others from 200 or so.
    pub number: u8,
    /// Degrees above the horizon, and from north.
    pub up: u8,
    pub around: u16,
    /// dB-Hz; from about 25 it is of use.
    pub signal: u8,
    pub used: bool,
}

/// A person or a place on the map.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pin {
    pub at: World,
    pub name: Str<48>,
}

/// A map on the card.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MapArea {
    pub name: Str<48>,
    pub bytes: u64,
    /// The age of its data; `None` if the source did not say.
    pub day: Option<Day>,
    /// Percent of a download.
    pub loading: Option<u8>,
    /// Why the download waits or has ended; empty while it goes on.
    pub trouble: &'static str,
    /// It cannot be deleted, and has these zoom levels.
    pub built_in: Option<(u8, u8)>,
}

/// Where maps can be fetched from.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MapSource {
    pub name: Str<32>,
    /// Its owner allows copies on the device.
    pub offline: bool,
    /// One finished map, and nothing to choose an area from.
    pub whole: bool,
}

/// The server that the owner has for maps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MapServer {
    /// Of its list of files; empty if there is none.
    pub address: Str<128>,
    /// What stands in the way of its list; empty if it is there.
    pub trouble: &'static str,
    /// The answer came with https: whether a recording of that stays closed to
    /// a quantum computer.
    pub quantum: Option<bool>,
}

/// What fetching an area would mean.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AreaPlan {
    pub name: Str<48>,
    pub bytes: u64,
    /// The bytes are an estimate.
    pub rough: bool,
    /// More than one map can hold.
    pub too_large: bool,
}

/// An area to fetch: its corners and how much of it, from 0 to 4.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AreaWish {
    pub from: World,
    pub to: World,
    pub detail: u8,
    pub source: usize,
}

/// The track that is being recorded.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Trip {
    pub paused: bool,
    pub seconds: u32,
    pub metres: u32,
    pub climb: u32,
}

/// A finished track on the card.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TrackFile {
    pub name: Str<48>,
    pub at: Moment,
    pub bytes: u64,
}

/// The finished track that is shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TrackShown {
    pub name: Str<48>,
    /// `None` while it is read; false if that is not possible.
    pub ready: Option<bool>,
    pub trip: Trip,
    /// Its marked places, also those that [`Maps::shown_place`] has no room
    /// for.
    pub places: u16,
    /// The corners of what it covers.
    pub from: World,
    pub to: World,
}

/// Whether a track that was finished is in its file.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Saving {
    /// Or there is none.
    #[default]
    Done,
    Writing,
    /// It waits for one.
    NoCard,
    /// It is tried again.
    Failed,
}

/// Why a place is not kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaceFault {
    NoCard,
    Full,
    Busy,
    /// Its file has more in it than HandOS knows, which would be lost.
    Foreign,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TripKey {
    Start,
    Pause,
    GoOn,
    /// Remembers this place in the track.
    Mark,
    /// Ends the track and keeps it on the card.
    Finish,
}

pub trait Maps {
    /// Calls `put` for each picture of the view that is ready, with its place
    /// from the view's corner. What is missing is made, the middle first, and
    /// [`Notice::Changed`](crate::Notice::Changed) tells when to ask again.
    fn draw_map(&self, v: &MapView, put: &mut dyn FnMut(i32, i32, &[u32; MAP_WORDS]));
    /// The middle and the zoom where the map was left, or where to begin.
    fn map_place(&self) -> (World, u8);
    fn set_map_place(&mut self, at: World, zoom: u8);
    /// Who made the data, for the corner of the map.
    fn map_credit(&self) -> Str<64>;
    /// Why a part of the map that should come from the network does not; empty
    /// if nothing is wrong.
    fn map_trouble(&self) -> &'static str {
        ""
    }
    /// `None` without GPS, or as long as it finds nothing.
    fn fix(&self) -> Option<Fix>;
    fn satellite(&self, i: usize) -> Option<Satellite>;
    /// Forgets what the receiver knows, for when it is stuck.
    fn restart_gps(&mut self);
    /// People who share their position.
    fn pin(&self, i: usize) -> Option<Pin>;
    /// A result of [`Finder`](super::Finder).
    fn place(&self, id: u32) -> Option<Pin>;
    /// The zoom from which the map itself writes the name of this result.
    fn named_from(&self, id: u32) -> Option<u8>;
    /// The north-western and south-eastern corners of all maps together. The
    /// first may lie east of the second, across the date line.
    fn map_edges(&self) -> Option<(World, World)>;
    fn area(&self, i: usize) -> Option<MapArea>;
    /// Its middle, and a zoom that shows it whole.
    fn area_place(&self, i: usize) -> Option<(World, u8)>;
    /// Fetches it again, or goes on with a download that has ended. False if
    /// there is nowhere to fetch it from.
    fn update_area(&mut self, i: usize) -> bool;
    fn delete_area(&mut self, i: usize);
    fn map_server(&self) -> MapServer;
    /// Uses this address from now on; an empty one for none. If it cannot be
    /// used, says why, and nothing changes.
    ///
    /// # Errors
    /// The reason, in a few words.
    fn set_map_server(&mut self, address: &str) -> Result<(), &'static str>;
    fn map_source(&self, i: usize) -> Option<MapSource>;
    fn plan_area(&self, w: &AreaWish) -> AreaPlan;
    fn fetch_area(&mut self, w: &AreaWish);
    fn trip(&self) -> Option<Trip>;
    fn trip_key(&mut self, k: TripKey);
    /// Its points from the start, thinned out.
    fn trip_point(&self, i: usize) -> Option<World>;
    /// The owner's places, the newest first.
    fn my_place(&self, i: usize) -> Option<Pin>;
    /// Changes place `i`, or keeps a new one.
    fn keep_place(&mut self, i: Option<usize>, p: &Pin) -> Result<(), PlaceFault>;
    /// False if that is not possible now, as for the next.
    fn trash_place(&mut self, i: usize) -> bool;
    /// The one deleted last.
    fn restore_place(&mut self) -> bool;
    /// Reads the list of finished tracks, if that was not done yet.
    fn look_for_tracks(&mut self);
    fn track_list(&self) -> Listing;
    fn track_file(&self, i: usize) -> Option<TrackFile>;
    /// The id by which it comes back.
    fn trash_track(&mut self, i: usize) -> Option<u32>;
    fn track_saving(&self) -> Saving;
    fn open_track(&mut self, i: usize);
    /// The same with a file of the list in Files. False if it is not on the
    /// card.
    fn open_track_file(&mut self, i: usize) -> bool;
    fn track_shown(&self) -> Option<TrackShown>;
    fn shown_point(&self, i: usize) -> Option<World>;
    /// A place that is marked in it.
    fn shown_place(&self, i: usize) -> Option<Pin>;
}

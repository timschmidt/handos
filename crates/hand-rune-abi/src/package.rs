//! Apps as files.
//!
//! In one file, an app is its source text with a head of comments, so it can
//! be read, compared, mailed and edited anywhere:
//!
//! ```text
//! // HandOS app 1
//! // id: habits
//! // name: Habits
//! // category: Daily
//! // version: 3
//! // uses: tasks-read http
//! // icon: 0000000000000000…   (256 hexadecimal digits: 32 × 32 bits)
//! // check: 1a2b3c4d
//!
//! pub fn start() { …
//! ```
//!
//! The head ends at the first empty line. As a folder, the same lines without
//! their slashes are in `app.txt`, the icon in `icon.bin` (128 bytes, a row
//! after the other, the leftmost pixel in the highest bit, 1 is black), and
//! the source in `main.rn`. Lines with other words are skipped, so that later
//! versions can add some. `check` is a CRC-32 of the source; a file without
//! it is taken as it is.

use crate::bytes::Text;
use crate::calls::{Permission, Permissions};
use crate::msg::SOURCE_MAX;
use core::fmt::{self, Write};

/// The first line of a single file.
pub const FIRST_LINE: &str = "// HandOS app 1";
pub const ICON_BYTES: usize = 128;
/// Room for any head.
pub const HEAD_MAX: usize = 1024;
/// The largest single file.
pub const FILE_MAX: usize = HEAD_MAX + SOURCE_MAX;
/// Names of the files in an app's folder.
pub const FILES: [&str; 3] = ["app.txt", "icon.bin", "main.rn"];

pub type Icon = [u8; ICON_BYTES];

/// What is known of an app without starting it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Manifest {
    /// Its folder and its identity: a to z, 0 to 9 and `-`. An app with the
    /// same one replaces the older.
    pub id: Text<24>,
    pub name: Text<24>,
    pub category: Text<24>,
    pub version: u16,
    /// What it may ask for. HandOS writes this list from the compiled
    /// program; a function outside of it is refused.
    pub uses: Permissions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BadPackage {
    /// The first line is missing.
    NotAnApp,
    /// Made for a later HandOS.
    TooNew,
    TooLarge,
    /// Not UTF-8, or the checksum is wrong.
    Damaged,
    /// This line of the head is missing or makes no sense.
    Line(&'static str),
    /// The source has characters that nobody sees, or that turn the text
    /// around them: who reads it would read something else than what runs.
    Hidden,
}

impl fmt::Display for BadPackage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnApp => f.write_str("This is not a HandOS app"),
            Self::TooNew => f.write_str("This app needs a newer HandOS"),
            Self::TooLarge => write!(f, "The app is larger than {} KB", FILE_MAX / 1024),
            Self::Damaged => f.write_str("The app's file is damaged"),
            Self::Line(what) => write!(f, "The app's {what} is missing or wrong"),
            Self::Hidden => f.write_str("The app's text has characters that cannot be seen"),
        }
    }
}

/// An app in memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Package<'a> {
    pub manifest: Manifest,
    pub icon: Option<Icon>,
    pub source: &'a str,
}

/// Whether `s` can be an app's id.
#[must_use]
pub fn is_id(s: &str) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=24).contains(&s.len()) && s.bytes().all(plain) && !s.starts_with('-') && !s.ends_with('-')
}

/// An id from a name: "Tea timer" becomes "tea-timer".
#[must_use]
pub fn id_of(name: &str) -> Text<24> {
    let mut id = Text::default();
    let mut gap = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() && id.len() + 1 + usize::from(gap) <= 24 {
            if gap && !id.is_empty() {
                id.push("-");
            }
            gap = false;
            id.push(c.to_ascii_lowercase().encode_utf8(&mut [0; 4]));
        } else {
            gap = true;
        }
    }
    if id.is_empty() { "app".into() } else { id }
}

/// A name or category: seen by the owner, so nothing invisible.
fn is_name(s: &str) -> bool {
    (1..=24).contains(&s.len()) && s.trim() == s && !s.chars().any(is_hidden)
}

/// Control characters, and those that turn or hide text around them.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}')
        || matches!(c, '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}')
        || matches!(c, '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}')
        || matches!(c, '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

fn hex(s: &str) -> Option<Icon> {
    let mut icon = [0; ICON_BYTES];
    if s.len() != 2 * ICON_BYTES || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (b, d) in icon.iter_mut().zip(s.as_bytes().as_chunks::<2>().0) {
        *b = u8::from_str_radix(core::str::from_utf8(d).ok()?, 16).ok()?;
    }
    Some(icon)
}

/// Reads the lines of a head.
fn head<'a>(lines: impl Iterator<Item = &'a str>) -> Result<(Manifest, Option<Icon>, Option<u32>), BadPackage> {
    use BadPackage::Line;
    let (mut id, mut name, mut icon, mut check) = (None, None, None, None);
    let (mut category, mut version, mut uses) = (Text::new("Apps"), 1, Permissions::default());
    for line in lines {
        let Some((key, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match key.trim() {
            "id" => id = Some(v).filter(|v| is_id(v)).ok_or(Line("id"))?.into(),
            "name" => name = Some(v).filter(|v| is_name(v)).ok_or(Line("name"))?.into(),
            "category" => category = Some(v).filter(|v| is_name(v)).ok_or(Line("category"))?.into(),
            "version" => version = v.parse().map_err(|_| Line("version"))?,
            "uses" => {
                for word in v.split_whitespace() {
                    // An unknown one belongs to functions that do not exist here.
                    uses.set(Permission::named(word).ok_or(BadPackage::TooNew)?, true);
                }
            }
            "icon" => icon = Some(hex(v).ok_or(Line("icon"))?),
            "check" => check = Some(u32::from_str_radix(v, 16).map_err(|_| Line("check"))?),
            _ => {}
        }
    }
    let name: &str = name.ok_or(Line("name"))?;
    let id = id.map_or_else(|| id_of(name), |id: &str| id.into());
    Ok((Manifest { id, name: name.into(), category, version, uses }, icon, check))
}

fn text(b: &[u8]) -> Result<&str, BadPackage> {
    core::str::from_utf8(b).map_err(|_| BadPackage::Damaged)
}

/// A source text in which all that runs can be read.
fn open_source(s: &str) -> Result<&str, BadPackage> {
    let hides = s.chars().any(|c| is_hidden(c) && !matches!(c, '\n' | '\r' | '\t'));
    if hides { Err(BadPackage::Hidden) } else { Ok(s) }
}

/// Reads an app in one file.
///
/// # Errors
///
/// Says what is wrong with it.
pub fn read(file: &[u8]) -> Result<Package<'_>, BadPackage> {
    if file.len() > FILE_MAX {
        return Err(BadPackage::TooLarge);
    }
    let start = file.get(..FIRST_LINE.len()).ok_or(BadPackage::NotAnApp)?;
    if start != FIRST_LINE.as_bytes() {
        let other = start.starts_with(b"// HandOS app ");
        return Err(if other { BadPackage::TooNew } else { BadPackage::NotAnApp });
    }
    let all = text(file)?;
    // Where the first empty line begins and ends.
    let mut at = 0;
    let (end, source) = loop {
        if at == all.len() {
            // It was cut off before its text began.
            return Err(if at > HEAD_MAX { BadPackage::TooLarge } else { BadPackage::Damaged });
        }
        let line = all[at..].find('\n').map_or(all.len(), |n| at + n + 1);
        if all[at..line].trim().is_empty() {
            break (at, line);
        }
        at = line;
    };
    if end > HEAD_MAX {
        return Err(BadPackage::TooLarge);
    }
    let lines = all[..end].lines().skip(1).map(|l| l.trim_start_matches('/'));
    let (manifest, icon, check) = head(lines)?;
    let source = &all[source..];
    if source.len() > SOURCE_MAX {
        return Err(BadPackage::TooLarge);
    }
    if check.is_some_and(|c| c != check_of(source)) {
        return Err(BadPackage::Damaged);
    }
    Ok(Package { manifest, icon, source: open_source(source)? })
}

/// Reads an app from the files of its folder.
///
/// # Errors
///
/// Says what is wrong with it.
pub fn read_folder<'a>(app: &[u8], icon: Option<&[u8]>, source: &'a [u8]) -> Result<Package<'a>, BadPackage> {
    if app.len() > HEAD_MAX || source.len() > SOURCE_MAX {
        return Err(BadPackage::TooLarge);
    }
    let (manifest, _, _) = head(text(app)?.lines())?;
    let icon = icon.map(|i| i.try_into().map_err(|_| BadPackage::Line("icon"))).transpose()?;
    Ok(Package { manifest, icon, source: open_source(text(source)?)? })
}

/// Writes the lines of a head, each after `mark`.
fn write_head(m: &Manifest, mark: &str, out: &mut dyn Write) -> fmt::Result {
    writeln!(out, "{mark}id: {}\n{mark}name: {}\n{mark}category: {}", m.id, m.name, m.category)?;
    writeln!(out, "{mark}version: {}", m.version)?;
    if !m.uses.is_empty() {
        write!(out, "{mark}uses:")?;
        for p in m.uses.iter() {
            write!(out, " {}", p.name())?;
        }
        writeln!(out)?;
    }
    Ok(())
}

/// Writes `app.txt`.
///
/// # Errors
///
/// Those of `out`.
pub fn write_app_txt(m: &Manifest, out: &mut dyn Write) -> fmt::Result {
    write_head(m, "", out)
}

impl Package<'_> {
    /// Writes the app as one file.
    ///
    /// # Errors
    ///
    /// Those of `out`.
    pub fn write(&self, out: &mut dyn Write) -> fmt::Result {
        writeln!(out, "{FIRST_LINE}")?;
        write_head(&self.manifest, "// ", out)?;
        if let Some(icon) = &self.icon {
            write!(out, "// icon: ")?;
            icon.iter().try_for_each(|b| write!(out, "{b:02x}"))?;
            writeln!(out)?;
        }
        writeln!(out, "// check: {:08x}\n", check_of(self.source))?;
        out.write_str(self.source)
    }
}

/// CRC-32 as in zip and PNG files.
#[must_use]
pub fn crc32(b: &[u8]) -> u32 {
    crc(b.iter().copied())
}

/// The checksum of a source text. Carriage returns do not count: mail
/// programs add them to the ends of lines.
fn check_of(source: &str) -> u32 {
    crc(source.bytes().filter(|b| *b != b'\r'))
}

fn crc(b: impl Iterator<Item = u8>) -> u32 {
    !b.fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(b), |c, _| if c & 1 == 0 { c >> 1 } else { c >> 1 ^ 0xedb8_8320 }))
}

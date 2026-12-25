//! `flash` on the bench: may a page be written twice without an erase, as
//! `hand-pim` does when it wipes private text? One sector of the partition
//! `records`, its last, erased twice. Destroys what is there.
use crate::flash::{self, Area, SECTOR};
use embassy_time::Instant;
use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use esp_println::println;

async fn holds(area: &mut Area, at: u32, expected: impl Fn(u32) -> u8) -> bool {
    let mut b = [0; 64];
    for from in (0..SECTOR).step_by(64) {
        if area.read(at + from, &mut b).await.is_err() {
            return false;
        }
        if (from..).zip(b).any(|(i, b)| b != expected(i)) {
            return false;
        }
    }
    true
}

pub async fn run() {
    let Some(mut area) = flash::area(flash::RECORDS) else {
        return println!("hand_error no partition for records");
    };
    let at = area.len() - SECTOR;
    let text = |i: u32| (i * 7 + i / 256) as u8;
    let mut page = [0; 256];

    let start = Instant::now();
    let erased = area.erase(at, at + SECTOR).await;
    println!(
        "hand_flash erase={erased:?} us={} empty={}",
        start.elapsed().as_micros(),
        holds(&mut area, at, |_| 255).await
    );
    let start = Instant::now();
    for from in (0..SECTOR).step_by(256) {
        for (i, b) in (from..).zip(&mut page) {
            *b = text(i);
        }
        _ = area.write(at + from, &page).await;
    }
    println!("hand_flash write_4096 us={} good={}", start.elapsed().as_micros(), holds(&mut area, at, text).await);

    // What a wiped record looks like: zeros over pieces of 4 bytes and more,
    // at places that begin and end within a page or cross into the next.
    let wiped = |i: u32| (100..104).contains(&i) || (516..700).contains(&i) || (1000..1100).contains(&i);
    for (from, len) in [(100u32, 4usize), (516, 184), (1000, 100)] {
        let start = Instant::now();
        let r = area.write(at + from, &[0; 184][..len]).await;
        println!("hand_flash zeros at={from} len={len} {r:?} us={}", start.elapsed().as_micros());
    }
    let good = holds(&mut area, at, |i| if wiped(i) { 0 } else { text(i) }).await;
    println!("hand_flash second_write_and_neighbours_good={good}");
    // Only some bits more, in a word that keeps the others.
    _ = area
        .write(
            at + 2048,
            &(u32::from_le_bytes([text(2048), text(2049), text(2050), text(2051)]) & 0xffff_ff00).to_le_bytes(),
        )
        .await;
    let good = holds(&mut area, at, |i| if wiped(i) || i == 2048 { 0 } else { text(i) }).await;
    println!("hand_flash one_byte_of_a_word_good={good}");
    _ = area.erase(at, at + SECTOR).await;
    println!("hand_flash erased_again={}", holds(&mut area, at, |_| 255).await);

    // How long looking through a whole store takes, sector by sector.
    let start = Instant::now();
    let (mut sum, mut b) = (0u32, [0; 1024]);
    for from in (0..area.len()).step_by(b.len()) {
        _ = area.read(from, &mut b).await;
        sum = b.as_chunks::<4>().0.iter().fold(sum, |s, w| s ^ u32::from_le_bytes(*w));
    }
    println!("hand_flash read_all bytes={} us={} sum={sum:08x}", area.len(), start.elapsed().as_micros());
    println!("hand_done");
}

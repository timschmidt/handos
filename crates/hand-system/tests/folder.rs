//! A card that cannot be written.

use hand_apps::services::{Files, FolderState};
use hand_fs::host::{blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::Work;
use hand_system::folder::{Folder, Rows};
use hand_system::listing::{NextList, SLOTS, Slot};

#[test]
fn a_protected_card_keeps_its_files_and_says_so() {
    let mut disk = blank(FsKind::ExFat, 8, 64 << 11);
    let mut cache = [CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(&mut disk, &mut cache, MountOptions::default()).await.unwrap();
        let f = v.open("/a.txt", OpenMode::CreateNew).await.unwrap();
        v.close(f).await.unwrap();
        v.unmount().await.1.unwrap();
        let options = MountOptions { read_only: true, ..MountOptions::default() };
        let mut v = Volume::mount(&mut disk, &mut cache, options).await.unwrap();
        let mut rows = Box::new(Rows::new());
        let mut f = Folder::new(&mut rows, &[]);
        f.set_card(true);
        let (mut slots, mut next) = (vec![Slot::NEW; SLOTS], NextList::new());
        next.set_slots(&mut slots);
        while f.step(&mut v, &mut next, None).await != Work::Idle {}
        assert_eq!((f.folder_state(), f.files(), f.take_failed()), (FolderState::Ready, 1, None));
        f.trash_file(0);
        while f.step(&mut v, &mut next, None).await != Work::Idle {}
        assert_eq!((f.folder_state(), f.files(), f.take_failed()), (FolderState::Ready, 1, Some(false)));
        f.trash_in("", 0, "a.txt");
        f.trash_in("/no/such", 0, "a.txt");
        while f.step(&mut v, &mut next, None).await != Work::Idle {}
        assert_eq!((f.folder_state(), f.files()), (FolderState::Ready, 1));
    });
}

//! On a FAT card a long name has a short one beside it, `HANDOS~1`.

use embassy_futures::block_on;
use hand_fs::host::{SparseDisk, blank};
use hand_fs::{CacheSlot, FsKind, MountOptions, Volume};
use hand_system::put::{Cards, Failed, Memory, Put};

struct One(Volume<'static, SparseDisk>);

impl Cards for One {
    type Device = SparseDisk;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        f(&mut self.0).await
    }
}

/// Nothing gets into the folder of the system by its other name, also if that
/// folder is only made on the way.
#[test]
fn the_short_name_of_our_folder() {
    for there in [true, false] {
        let cache = Box::leak(Box::new([CacheSlot::EMPTY; 8]));
        let disk = blank(FsKind::Fat16, 8, 64 << 11);
        let mut card = One(block_on(Volume::mount(disk, cache, MountOptions::default())).unwrap());
        if there {
            block_on(card.0.create_dir("/.handos")).unwrap();
            assert!(block_on(card.0.exists("/HANDOS~1")).unwrap());
        }
        for path in ["/HANDOS~1/apps/x", "/handos~1/x"] {
            let done = block_on(Put::begin(&mut card, path, 1, &mut Box::new(Memory::new())));
            assert_eq!(done.err(), Some(Failed::Path), "{path} {there}");
        }
        assert!(!block_on(card.0.exists("/.handos/apps")).unwrap());
    }
}

//! What a connection takes of heap and stack. Pointers are twice as long here
//! as on the device, so its numbers are lower.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use hand_net::http::{Buffers, Client, Get};
use hand_net::tiles::Purpose::Keep;
use hand_net::tls::Tls;
use rcgen::{CertifiedIssuer, KeyPair, PKCS_RSA_SHA256};

use crate::net::{Net, run};
use crate::tls::{CRYPTO, at, https, issuer_params, leaf, leaf_params, root, rsa_key};

struct Counting;

thread_local! {
    /// Bytes in use by this thread, and the most there were.
    static HEAP: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

fn count(n: isize) {
    let _ = HEAP.try_with(|h| {
        let now = h.get().0 + n;
        h.set((now, h.get().1.max(now)));
    });
}

// SAFETY: passes everything on to the system's allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size() as isize);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static HEAP_COUNTER: Counting = Counting;

/// What `f` leaves in use, and the most it had in use.
async fn heap<R>(f: impl AsyncFnOnce() -> R) -> (R, isize, isize) {
    let before = HEAP.get().0;
    HEAP.set((before, before));
    let r = f().await;
    let (now, most) = HEAP.get();
    (r, now - before, most - before)
}

const DEEP: usize = 512 * 1024;
const PAGE: usize = 4096;

/// Fills the stack below with a pattern, or counts how much of it is gone.
#[inline(never)]
fn stack(paint: bool) -> usize {
    let mut a = std::mem::MaybeUninit::<[u8; DEEP]>::uninit();
    let p = a.as_mut_ptr().cast::<u8>();
    // SAFETY: inside of `a`; what was not written since holds the pattern.
    unsafe {
        if paint {
            (0..DEEP).for_each(|i| p.add(i).write_volatile(0xa5));
            return 0;
        }
        // The call of this function itself touches one word of every page.
        let used = |page: &usize| (0..PAGE).filter(|i| p.add(page * PAGE + i).read_volatile() != 0xa5).count() > 16;
        DEEP - PAGE * (0..DEEP / PAGE).take_while(|page| !used(page)).count()
    }
}

#[test]
fn of_a_connection() {
    let small = root();
    let key = |bits| KeyPair::from_pkcs8_der_and_sign_algo(&rsa_key(bits).as_slice().into(), &PKCS_RSA_SHA256).unwrap();
    let large = CertifiedIssuer::self_signed(issuer_params("Large root"), key(4096)).unwrap();
    let middle = CertifiedIssuer::signed_by(issuer_params("Large intermediate"), key(2048), &large).unwrap();
    let with = [
        ("P-384", https(leaf(leaf_params("maps.test"), &small, &[]))),
        ("RSA", https(leaf(leaf_params("maps.test"), &middle, &[&middle]))),
    ];
    let own = [&small.der()[..], &large.der()[..]];
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    // One runtime for all: a timer that was dropped holds on to it for a while.
    run(async {
        let (tls, kept, _) = heap(async || Tls::new(&CRYPTO, at(1_811_808_000), &own).unwrap()).await;
        println!("shared: {kept} bytes of heap; buffers: {}", size_of::<Buffers>());
        assert!(kept < 16 * 1024);
        // The first round makes what the thread keeps.
        for (i, (kind, server)) in [&with[0], &with[0], &with[1]].into_iter().enumerate() {
            let url = format!("https://maps.test:{}/", server.port);
            stack(true);
            let ((), left, most) = heap(async || {
                let mut client = Client::new(&net, &net, &tls, &mut buffers);
                let mut out = [0; 64];
                let mut reply = client.get(&Get::new(&url, Keep)).await.unwrap();
                assert_eq!(reply.read_all(&mut out).await.unwrap(), b"hello");
            })
            .await;
            let deep = stack(false);
            println!("{kind}: {most} bytes of heap at most, {left} left, {deep} of stack");
            assert!(most < 48 * 1024 && (i == 0 || left < 512), "{kind}: {most} {left}");
        }
    });
}

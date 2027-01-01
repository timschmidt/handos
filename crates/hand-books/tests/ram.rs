//! The Books model's RAM: every buffer is fixed; these are the
//! figures (host, 64-bit; the device's 32-bit layout is the same or
//! smaller: no pointers in the large parts).
//! `cargo test -p hand-books --test ram -- --nocapture` prints them.

use core::mem::size_of;

use hand_books::convert::{Converter, MetaReader};
use hand_books::epub::Epub;
use hand_books::files::{BookState, LibRecord};
use hand_books::inflate::{Inflate, SCRATCH};
use hand_books::layout::{Liner, Pager, Paginator};
use hand_books::opf::Doc;
use hand_books::shelf::{Book, Books, Desk, Library, Shelf, WINDOW};
use hand_books::xhtml::Xhtml;
use hand_books::zip::{CdWalk, Name};

#[test]
fn ram_figures() {
    let rows = [
        ("Books (model and card side)", size_of::<Books>()),
        ("Shelf (the model: the UI side)", size_of::<Shelf>()),
        ("  Book (text window, contents window, index cache, state)", size_of::<Book>()),
        ("  Library (sort order, row window)", size_of::<Library>()),
        ("  BookState (position, 12 bookmarks)", size_of::<BookState>()),
        ("Desk (the card side: the work, files, I/O buffer)", size_of::<Desk>()),
        ("Converter (decoder, parser, writer)", size_of::<Converter>()),
        ("MetaReader (library search)", size_of::<MetaReader>()),
        ("Paginator", size_of::<Paginator>()),
        ("Liner", size_of::<Liner>()),
        ("Pager", size_of::<Pager>()),
        ("LibRecord", size_of::<LibRecord>()),
        ("Epub (the EPUB job, without its scratch)", size_of::<Epub>()),
        ("  Doc (a package document being read)", size_of::<Doc>()),
        ("  Xhtml (content document parser)", size_of::<Xhtml>()),
        ("  Inflate (decoder state)", size_of::<Inflate>()),
        ("  CdWalk (central directory reader)", size_of::<CdWalk>()),
        ("  Name (a path)", size_of::<Name>()),
        ("Scratch lent for EPUB (window + Huffman tables)", SCRATCH),
    ];
    for (name, n) in rows {
        eprintln!("{name:60} {n:6} B");
    }
    assert!(size_of::<Book>() >= WINDOW);
    // Upper bounds, so that growth is noticed. The search and the conversion
    // share one union; the layout is beside it, and each has a buffer of its own.
    // An open file has 8 bytes more since it knows whether its chain may have changed.
    // A reading state knows which text its places are in: 8 bytes in the book, and
    // in what waits to be written. And the desk counts what the card refuses.
    assert!(size_of::<Books>() <= 19_768, "{} B", size_of::<Books>());
    assert!(size_of::<Shelf>() <= 7_712, "{} B", size_of::<Shelf>());
    assert!(size_of::<Desk>() <= 12_056, "{} B", size_of::<Desk>());
    assert!(size_of::<Epub>() <= 2_944, "{} B", size_of::<Epub>());
    assert!(size_of::<Liner>() + size_of::<Pager>() <= 160, "{} B", size_of::<Liner>() + size_of::<Pager>());
}

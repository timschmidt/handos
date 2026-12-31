// What stays in the browser: the device's flash and card in pieces of 4 KB, in one IndexedDB database.

const NAME = 'handos-try', PIECES = 'pieces', MARKS = 'marks';
const PIECE = 4096, HEAD = 8, PLACE = 2 ** 32;

const done = (request) => new Promise((ok, bad) => {
  request.onsuccess = () => ok(request.result);
  request.onerror = () => bad(request.error);
});

const finished = (t) => new Promise((ok, bad) => {
  t.oncomplete = () => ok();
  t.onabort = t.onerror = () => bad(t.error);
});

export class Store {
  constructor(db) { this.db = db; }

  static async open() {
    const request = indexedDB.open(NAME, 1);
    request.onupgradeneeded = () => {
      request.result.createObjectStore(PIECES);
      request.result.createObjectStore(MARKS);
    };
    const db = await done(request);
    // Another page erases it.
    db.onversionchange = () => db.close();
    return new Store(db);
  }

  static erase() {
    return new Promise((ok, bad) => {
      const request = indexedDB.deleteDatabase(NAME);
      request.onsuccess = () => ok();
      request.onerror = () => bad(request.error);
      request.onblocked = () => bad(new Error('blocked'));
    });
  }

  close() { this.db.close(); }

  async read() {
    const t = this.db.transaction([PIECES, MARKS]);
    const [keys, all, marks] = await Promise.all([
      done(t.objectStore(PIECES).getAllKeys()),
      done(t.objectStore(PIECES).getAll()),
      done(t.objectStore(MARKS).getAllKeys()),
    ]);
    return { pieces: keys.map((k, i) => [Math.floor(k / PLACE), k % PLACE, all[i]]), marks };
  }

  /// Keeps what `changes` of the module gave, all of it or nothing.
  keep(all) {
    const t = this.db.transaction([PIECES], 'readwrite', { durability: 'relaxed' });
    const to = t.objectStore(PIECES), view = new DataView(all.buffer, all.byteOffset, all.byteLength);
    for (let at = 0; at < all.length; at += HEAD + PIECE) {
      to.put(all.slice(at + HEAD, at + HEAD + PIECE), view.getUint32(at, true) * PLACE + view.getUint32(at + 4, true));
    }
    // The page may be gone before it could hear that all of them are done.
    t.commit?.();
    return finished(t);
  }

  mark(name) {
    const t = this.db.transaction([MARKS], 'readwrite');
    t.objectStore(MARKS).put(true, name);
    return finished(t);
  }
}

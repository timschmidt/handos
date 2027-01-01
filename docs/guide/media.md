# Music, reader, pictures, recorder, games

All but the games need a [memory card](first-start.md#a-memory-card).

## Music

Plays MP3, FLAC and WAV from the card, through the headphones of the audio model. Ogg Vorbis and Opus are in the library too, but the device cannot play them yet, and says so. While there is no card in the device, the app says so; its place in Home stays the same. Other kinds, such as M4A and WMA, are not in the library; opened in Files they say “This kind of file cannot be played”.

![Music](../../design/screens/70-music.png)

The first time, choose **Library** and let it look for your music. Then it is sorted into **Albums**, **Artists**, **Songs** and **Playlists**. Music goes on while you use other apps.

A playlist is an M3U file in the folder `Playlists` or `Music` of the card, or outside of any folder. **Add to a playlist** puts a song at the end of one, or into a **New playlist**: on the page Music the song that plays, in a list of songs the chosen one. New lists are called “Playlist 1” and so on; **Files** can rename them. Songs cannot be taken out on the device yet, only on a computer.

**Lyrics** shows the words of the song that plays. They come from a file beside it that has the same name and the ending `.lrc`, or from the tags of an MP3 or FLAC file. If the lines have times, a mark goes along with the song and the page turns by itself. Otherwise you turn it, with the arrows or a tap, as in the reader.

![Lyrics](../../design/screens/70l-lyrics.png)

**Speed** plays slower or faster, from half to twice as fast, without changing the pitch: for talks, or to learn a tune. It stays so for all songs until you choose 1× or switch the device off. Any other speed stands below the line of the song.

| Keys | What they do |
|---|---|
| space | Pause, and on again |
| `sym` `S` | **Shuffle** |
| `sym` `O` | **Songs** |
| `sym` `P` | **Add to a playlist** |
| `sym` `L` | **Lyrics** |
| `sym` `V` | **Speed** |
| `sym` `R` | **Look for music again**, in the library |

On the device the player ran, but nobody has listened to it yet.

## Reader

Reads EPUB, FB2, text and Markdown from the folder `Books`. It remembers the page of each book.

![A book](../../design/screens/72-reader.png)

A new book is made ready once, which takes a moment. The space bar turns the page, and so do a tap at the right and a swipe. A book with copy protection cannot be read. If the card fails for a moment while you open a book, open it again: your place and bookmarks stay.

| Keys | What they do |
|---|---|
| space | Next page |
| `sym` `C` | **Contents** |
| `sym` `M` | **Bookmark this page** |
| `sym` `B` | **Bookmarks** |
| `sym` `F` | **Find in this book** |
| `sym` `R` | **Look for books again**, in the list of books |
| `sym` `W` | **Look on the whole card** |

A search begins at the open page. `⏎` goes to the next place.

## Pictures

Shows what lies in the folders `Pictures` and `DCIM`, in black and white dots: JPEG, PNG, BMP, GIF and QOI. A JPEG may have up to 268 megapixels, other kinds up to 100.

![Pictures](../../design/screens/73-pictures.png)

| Keys | What they do |
|---|---|
| `⏎` | Shows the picture; in the picture, twice as near and back |
| `O` `I` | **Nearer** and **Farther** |
| Arrows | Next and last picture; if it is nearer, another place of it |
| `R` | **Turn** by a quarter |
| space | Next picture |
| `sym` `L` | **On lock screen…** |
| `sym` `T` | **Delete**: it goes to the trash |

Two fingers bring a picture nearer, up to 16 times, and one finger moves it then. HandOS reads the file again for each new place, so after a moment it is as sharp as the file. Of a large photograph that takes a second or two; until then you see the last dots larger, and lines where nothing was read yet.

`sym` `S`, **Send…**, sends the picture to somebody in **Messages** by [Reticulum](messages.md#reticulum-over-wi-fi). It goes small, 192 dots on its longer side at most, and in black and white. The page **Send picture** shows it just as it will arrive. The file on the card stays as it is. The line is there once you have somebody to write to by Reticulum.

**On lock screen…** puts the middle of what you see on the lock screen, above the clock. Everybody who sees the device sees that picture, without a PIN. It lies in the device, not on the card, and it is not encrypted. **Lock screen picture** in the settings, **Security**, takes it away.

![A picture on the lock screen](../../design/screens/03b-lock-picture.png)

## Recorder

For talks and thoughts, with marks for the places that matter. It pauses music that plays, and nothing plays until you stop it. After that, press Play, and the music goes on where it was. A recording goes on while you use other apps. Taking the card out ends the recording; what was written before is kept, but for the last ten seconds.

![The recorder](../../design/screens/71-recorder.png)

Recordings lie in the folder `Recordings` of the card. The marks lie beside each in a small text file, and go along when you move, copy, rename or delete the recording in Files. A recording can also belong to [a note](organiser.md#notes).

## Games

**4096**, **Solitaire**, **Blocks**, **Bricks** and **Salvo**. Each is kept where you left it.

![Solitaire](../../design/screens/74b-solitaire.png)

`E` `S` `D` `F` are arrows here without `alt`, and for the other hand `I` `J` `K` `L`. `P` pauses. Everything can be done by finger too; **Help** explains each game.

| Keys | What they do |
|---|---|
| `sym` `N` | **New game** |
| `sym` `H` | **Help** |
| `sym` `S` | **Settings**, such as how hard it is |
| `sym` `R` | **Scores** |

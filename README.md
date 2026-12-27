# [Mallard](https://t.me/cryakwa_bot)
It quacks, quotes video captures and creates stickers.
# Features
## Stickers
Mallard can turn video captures, gifs, video files and images into stickers.

Use `/qva` for video stickers and `/snap` for static ones.

Use `/emoji` replying to sticker to convert into emoji (quick reaction) compatible format.

You can also use following parameters with `/qva`:
* `s<sec>` will crop video starting from `sec`, `sec` should be integer
* `e<sec>` will crop video to `sec`, `sec` should be integer
* `x<speed>` will change video speed to `speed`, `speed` can be provided in format: 123.123
* `r` — will invert video if present
* `b<id>` — adds speach bubble, 1 — right, 2 — up
* `j` — if provided converts video into emoji (quick reaction) compatible format.
* For example `/qva s5 e7 x2.5 r` will crop video from 00:05—00:07, invert it and speed it up by two times.

Reply `/keep` to a sticker to add it to the chat's own pack. `/snap` and `/qva` results go to a shared pack that only holds the latest 100.

![/qva example gif](media/example.gif)

## Sound
Reply to a voice message, track, video note or video. The syntax is the one from `/qva`.
* `/krya s5 e12 x0.5 r` cuts, slows down and reverses. Pitch follows speed; `p<semitones>` sets it separately, so `x2 p0` is faster in the same voice.
* `f300-3000` keeps only those frequencies (`f-200`, `f1k-` leave an end open).
* `/spectro` draws a spectrogram and says where the sound was cut off. `f200-4k` zooms in, `l` makes the scale linear.
* `/bpm` names the tempo and the two likeliest keys.

## Without the slash
`кря` followed by settings does what fits the message you reply to: `кря x0.5 r` changes a voice message, `кря s5 e7 r` makes a sticker from a video, `кря b1` one from a picture. It also stands in for the slash of any command: `кря roll 2d6`. A plain «кря» is still answered with a quack.

## Replies
* `/teach word → reply` teaches the chat a reply; `/teach 1/5 word → reply` answers one time in five. Reply to a sticker or voice message with `/teach word` to answer with it. `/forget word` undoes it.
* Built-in replies live in [content/triggers.toml](content/triggers.toml). Each has a `rate` (`rate = 40` answers one message in 40) and can be limited to hours and weekdays.
* `/triggers test <text>` shows what would answer and why. `/triggers test @03:00 @fri <text>` tests another moment.

## Music
* Spotify, Apple Music and Yandex Music links get a song.link page when addressed to the bot; `/feature ambient.music_links.all on` answers all of them.
* `/music` lists the week's tracks; `/feature music.digest on` posts the list every Sunday at 19:00.

## Watches
* `/watch dns example.com MX` and `/watch nix nixos-unstable` post to the chat when the record or channel changes. `/unwatch <number>` stops.

## Pond
An inline game: type the bot's name in any chat. Its places and stories come from a file at `$MALLARD_POND_PATH` that isn't in this repo; without it the game is off. The bot admin loads a new version by replying `/pond` to the file, and `cargo run --example pond_sim -- <file>` plays one at random. Presses only count with inline feedback enabled (`/setinlinefeedback` in @BotFather). The file can also hold a text adventure, where players type commands after the bot's name.

# Tests
`cargo test -- --test-threads=1`. Set `MALLARD_TEST_DATABASE_URL` to an empty Postgres database to run the storage tests there too; `--include-ignored` adds live lookups.

# Updates

A released Hearken game can update itself: it checks for a newer version,
tells the player, downloads it on request, and swaps it in, with every step
spoken. The developer can publish updates anywhere: on GitHub releases, on
any HTTPS host (a static site, a bucket, a CDN), or through a source the
game writes itself. Every update is signed with the game's own key, so an
update from a plain web host is as safe as one from GitHub.

The checks and the swap are in `hearken-update`, which has no window or
speech code. The screens are in `hearken-app`, behind its `update` feature.

## AG Now and app stores

When AG Now launches a game with `AGNOW=1`, Hearken hides Check for
updates, Update channel, and Check for updates at start. Startup and
manual checks make no update requests. The same controls are hidden on
platforms where the app store manages updates.

Games using the standard settings screen inherit this behavior. Custom
menus should use `ctx.updates.is_offered()` before adding update controls
or offering updates. This leaves saved update preferences intact for the
next ordinary launch. A direct check on AG Now still explains that AG Now
keeps the copy up to date.

The environment check treats a missing, empty, whitespace-only, or `0`
value as an ordinary launch; any other nonempty value enables AG Now mode.

## Turning it on

1. Turn on `hearken`'s `update` feature in the game's `Cargo.toml`.

2. Say where updates are published, from `Game::updates`:

   ```rust
   use hearken::UpdateConfig;

   impl hearken::Game for MyGame {
       // ...
       fn updates() -> Option<UpdateConfig> {
           // GitHub releases of owner/repo:
           UpdateConfig::github("My Game", "me", "my-game")
           // Or a manifest on any HTTPS host:
           // UpdateConfig::manifest_url(
           //     "My Game",
           //     "https://example.com/my-game/update-{channel}-{platform}.json",
           // )
       }
   }
   ```

   The first argument is the game's name as players hear it ("My Game
   version 1.4.0"). Optional settings:

   - `.channels(&["stable", "beta"])`: the channels a player can follow,
     the default first. With more than one, Settings gets an "Update
     channel" row. A channel is lowercase letters, digits and hyphens.
   - `.own_build(&["alpha"])`: channels whose players install only packages
     built for that channel (the manifest's `built`), never a steadier
     channel's package signed again for it. Use it when a copy shows
     content by the channel it was built for, so following the channel
     never installs a copy that hides what the player has. Such an update
     is ignored at the check, as if nothing were published.
   - `.manual("example.com slash my-game")`: where to get an update by hand,
     spoken when one cannot install itself. GitHub sources say their
     releases page unless told otherwise.
   - `.prompt_at_start()`: when startup finds an update, open the normal
     check and offer automatically, including download planning and the
     Download and restart, What's new, Remind me later and Skip choices.
     Skipped versions and disabled startup checks still stay quiet.
     Mark the home/title screen with `allows_update_prompt() -> true` on
     its `State` or `Menu` implementation. Offers wait while another screen
     is open. Automatic offers initially select Remind me later.
   - `.quiet()`: check at start without announcing or opening a prompt. The game reads
     `ctx.updates.available()` and offers it its own way, for instance by
     pushing `UpdatePromptScreen::new(update)` from its title screen.
   - `.no_check_at_start()`: only check when the player asks.

   A game with its own host implements `hearken::update::UpdateSource`: it
   finds the manifest's bytes for a game, platform and channel, and says
   where the archive is. It gets the same checks as the built-in sources.

3. Add `update = true` to `[package.metadata.hearken]`:

   ```toml
   [package.metadata.hearken]
   update = true
   ```

4. Run `hearken release`. The first time, it makes the game's update key
   and prints a line to commit:

   ```toml
   update-key = "ed25519:3d40…"
   ```

   Commit it. From then on, a release signed with any other key is refused.

## What players get

- **A check at start**, off the game loop, when the game starts. If there
  is a newer version, the game says so once, queued behind what it is
  saying: "My Game version 1.4.0 is available. To install it, choose Check
  for updates in Settings." The player can turn the check at start off.
- **Settings rows**: "Check for updates" (it reads "Install version 1.4.0"
  once the check at start found one), "Update channel" when the game has
  more than one, and "Check for updates at start".
- **The offer**: the version, its download size and the player's own
  version, then Download and restart, What's new, Remind me later, and Skip
  this version.
  A skipped version is not offered at start again; a later one is, and the
  player can still install the skipped one from Settings.
- **What's new**: the release notes, a line at a time with Up and Down, or
  all at once with Enter.
- **Only the files that changed**, for a zip release (Windows and Mac):
  files the player already has, byte for byte, are kept rather than
  downloaded, and the offer gives the smaller size ("3 megabytes of
  changes"). If that does not work out, the whole update downloads
  instead, and the game says so.
- **The download**: spoken at 25, 50 and 75 percent; Tab reads progress;
  Escape cancels at once and leaves the game as it was. A transfer that
  goes quiet for a minute stops and says so. Once it is checked and
  unpacked, the game starts the swap, says "Installing the update. The game
  closes and starts again by itself.", and quits.
- When this copy cannot update itself (a folder it cannot write to, a Mac
  app opened straight from a download), the update is saved somewhere the
  player can find, the home folder for an app or an AppImage, and the game
  says where.

These copies never update themselves, and say why when asked:

- developer builds: anything `hearken release` did not build with an update
  key, including `cargo run` and `hearken play` from source;
- a program run from a Cargo `target` folder, even a release build;
- iOS, where the App Store or TestFlight does it;
- a copy started by AG Now (`AGNOW` set to anything but `0`), which updates
  its games itself.

## Publishing a release

Each platform's release is built on its own computer or CI job, so each
writes its own manifest. `hearken release` writes, in `dist/`:

- the archive, `my-game-1.4.0-windows-x64.zip` (or `linux-x64.tar.gz`,
  `macos-arm64.zip`, `macos.zip` for Intel Macs);
- for a zip, its file index, `my-game-1.4.0-windows-x64.index.json`: each
  file in the archive, its size and SHA-256, and where its bytes are, so a
  player's copy can download only the files that changed;
- its signed manifest, `update-stable-windows-x64.json`, which signs the
  index's size and SHA-256 too.

A release built with `hearken release --portable` or `--no-portable`, the
other kind from the game's `portable` setting, gets no manifest of its own.
Its copies update from the usual build's manifest, so publish it beside the
usual build. One archive serves both kinds because they differ only in
`portable.txt` (and the names of the archive and its top folder): an update
keeps each copy the kind it is, whichever kind of archive it installs (see
[Portable and installed copies](#portable-and-installed-copies)). With
`update = true`, `hearken release` builds a release of either kind only for
a game whose Hearken does this, and says to run `hearken update`
when it is older. The usual build is checked too: every copy applies its
next update with the updater the last one shipped, so one later release
with an older updater would turn copies of the other kind into the usual
kind, and leave their saves behind, on the update after it.

`--channel=beta` publishes on another channel, and `--notes=NOTES.md` puts
release notes (Markdown) in the manifest.

```sh
hearken release --channel=stable --notes=NOTES.md
```

Upload the files, on every platform, under the names `hearken release`
gave them. The index is optional: without it, or if it cannot be fetched,
players download the whole archive.

- **GitHub**: as assets of one release. A player's copy reads the
  repository's newest 100 releases, newest first, and takes the first that
  has its channel's manifest, so a beta and a stable release can sit side
  by side. Drafts are skipped. For GitHub Enterprise, give the source its
  API: `GitHubReleases::new(owner, repo)?.api("https://git.example.com/api/v3")`
  with `UpdateConfig::new`.
- **Any HTTPS host**: in the folder the game's manifest URL points at. The
  URL may contain `{platform}`, `{channel}` and `{game}` (the package
  name), filled in on each check, so
  `https://example.com/my-game/update-{channel}-{platform}.json` finds
  `update-stable-linux-x64.json` there. The archive and its index are
  fetched from the same folder. Overwrite the manifest with each release.

Downloading only the changed files needs a host that answers HTTP range
requests (asking for part of a file), as GitHub, S3, most CDNs and most
web servers do. A host that does not still works: the whole archive
downloads.

A manifest may also name its archive's full HTTPS URL (`url`), to keep the
archives on another host; `hearken release` leaves it out. The index is
always beside the manifest.

Redirects are followed (GitHub's asset links redirect to its file
storage), up to five, but each address is checked before anything is sent
to it: a redirect to plain HTTP ends the request there, and so does one
from a server elsewhere to this computer (`localhost`) or to a private,
link-local or loopback IP address, such as the player's router. A source on
this computer, a developer's test server, may redirect within it.
Credentials a custom source sends (an `Authorization` or `Cookie` header)
are dropped once a redirect leaves the server they were meant for.

## Keys

The update key is the game's own and stays the same for good: every copy a
player has trusts only manifests signed with it.

- The secret is in the developer's config folder,
  `hearken/update-keys/<package>.key` (on Windows, `.hearken` in the home
  folder), made by the first `hearken release`.
  **Back it up.** If it is lost, players' copies accept no later update,
  and they must download one by hand.
- On CI, store its 64 hex digits (`hearken update-key --print` shows them)
  as a secret and pass it as `HEARKEN_UPDATE_SECRET`. Keys are never made
  on CI.
- The public half is committed as `update-key`, and `hearken release`
  builds it into the game through `hearken-update`'s build script
  (`HEARKEN_UPDATE_KEY`, with the package, version and channel beside it).
- `hearken update-key` shows where the key is and whether it matches the
  committed `update-key`. Never commit the secret.

## The manifest

```json
{
  "format": 1,
  "key": "ed25519:3d40…",
  "signature": "…128 hex digits…",
  "signed": "{\"format\":1,\"game\":\"my-game\",\"version\":\"1.4.0\",…}"
}
```

`signed` is the manifest itself, as a string; the Ed25519 signature covers
its exact bytes after the fixed prefix `hearken-update manifest v1\n`. Its
fields:

| Field | What it is |
|-------|------------|
| `format` | `1`. |
| `game` | The package name. |
| `version` | The release's version, as in `Cargo.toml`. |
| `channel` | The channel it is published on. |
| `platform` | `windows-x64`, `linux-x64`, `linux-arm64`, `macos-arm64` or `macos`. |
| `archive` | The archive's file name: letters, digits, `-`, `_`, `.`, `+`. |
| `url` | Optional: the archive's HTTPS URL, when it is not beside the manifest. |
| `size` | The archive's size in bytes. |
| `sha256` | The archive's SHA-256, in lowercase hex. |
| `notes` | Release notes, as Markdown. |
| `published` | Optional: when it was released, RFC 3339. |
| `index` | Optional, for a zip: the file index's name (`file`), size and SHA-256. |
| `built` | Optional: the channel the archive's copy was built for. `hearken release` sets it to `channel`; a manifest signed again for another channel keeps it. |

Copies made before `index` existed ignore it, as they ignore any field they
do not know, and download the whole archive. A manifest without it is a
whole download for every copy.

`key` only tells a developer which key signed a file; the game ignores it.

A copy refuses a manifest that is unsigned, signed with another key,
malformed, for another game, platform or channel, or not newer than the
running version. Versions compare as Cargo's do: `1.5.0-beta.2` is older
than `1.5.0`, and build metadata (`+linux`) is ignored. An older version is
never installed, so a host, a mirror or anyone in between cannot roll a
player back to a version with a known flaw.

## How an update is installed

1. The archive is downloaded, never more than its signed size, and its
   SHA-256 is checked against the signed one before anything opens it. A
   server that declares another size is refused at once.

   With a file index, the check (off the game loop) first fetches the index,
   the way the archive is fetched (it can be megabytes for a big game, so a
   slow line gets as long as it needs, and only a connection that goes quiet
   gives up), refuses it unless it is the size and SHA-256 the manifest
   signed and describes that very archive, then looks for each file of 64 KB
   or more where the install has it (below the archive's top folder, and for
   a Mac app below the app, as the update is laid out once unpacked). A file
   is kept only when it is the same size and its SHA-256, computed from the
   player's copy, is the signed one; the zip's CRC-32 is never trusted. When
   that saves at least a megabyte, the download fetches only the rest with
   range requests: every other entry and the zip's central directory, nearby
   parts in one request, at most 1,000 requests. Nothing of a kept file is
   fetched, not even its local header, so a run of kept files between two
   changed ones costs no request; a thousand kept sounds and one changed
   file is two or three requests, not a thousand. Each answer must be
   exactly the part asked for (status 206, the right `Content-Range`, no
   byte more or fewer), and the central directory must match the SHA-256 the
   index signs.

   The parts are written at their places in a file of the archive's
   signed size, the gaps left empty, and that is unpacked by the same code
   and with the same checks as a whole archive (step 2), except that a
   kept file is not read from a gap. In a folder install the player can
   write to, a kept file other than the program stays where it is: it is
   not copied into the update, nor hashed again, since the update is
   copied over the install and leaves it alone. It must still be the size
   and modified time it had when the check hashed it, or the whole archive
   downloads. In an app bundle, which is swapped whole, each kept file is
   copied from the install. If the update ends up installed by hand, the
   files left in place are copied into it first. A kept
   file's local header, which the unpack reads only to find where the
   entry's data starts, is written in as a stand-in that says just its
   length; that start must still be where the index signs it, and the
   entry's name, kind and mode come from the signed central directory.
   Every entry must be where the index says. A file, downloaded or copied,
   is cut off one byte past its signed size, so a tampered part cannot
   unpack to more than the file it stands for; Escape is heard while a
   file is being written, not only between files. Every file and link
   written must then be the signed size and SHA-256, read back from the
   disk, so the folder holds exactly what a whole download
   would have unpacked, with the same modes and links.

   Anything off, and the whole archive is downloaded after all, with
   everything above: a server that ignores ranges (answers 200) or sends
   another range, a short or long answer, a redirect it cannot follow, a
   hash that does not match, a kept file that changed, went or became a
   link since the check, or any other error. Only Escape stops it. A
   tar.gz (Linux) and an AppImage always download whole. A game's own
   `Fetch` gets ranges only if it implements `supports_ranges` and
   `open_range`; one that predates them downloads whole.
2. It is unpacked into a new folder under the system's temporary folder,
   as untrusted input even though it is signed: no entry may have an
   absolute path, a drive, `..` or `:`, nor on Windows a device name
   (`CON`, `NUL`, `COM1` and the like) or a trailing dot or space; only files, folders and links are
   allowed, never devices, pipes or hard links; a link must point down from
   where it is, and nothing is written through one; at most 200,000 entries,
   and at most 20 times the archive's size (never less than 32 MB, never
   more than 32 GB), counted as they are written. `__MACOSX` and `._` files
   from macOS are skipped. The update must hold the running program under
   the same name, or it is refused. Its `portable.txt` is then made to match
   the install's (see
   [Portable and installed copies](#portable-and-installed-copies)).

   The folder gets a random name and is made new (never one that is
   already there), and on Linux and macOS only the player's own user can
   open it (mode 0700): on Linux the temporary folder is `/tmp`, which every
   user on the machine shares. Folders left there by an update that never
   finished (the game was killed part-way) are removed a day later, the
   next time the game downloads an update.
3. A small script is written inside that folder, under a random name, as a
   new file that cannot be a link someone planted, and is started detached.
   It waits for the game's process to exit (up to five minutes, then gives
   up without touching anything), swaps the update in, starts the game
   again and deletes the folder, itself with it.

   - **A folder install** (Windows, Linux): before the game quits, each
     install file the update replaces is copied to a backup (only those,
     so an unchanged sound pack is never copied), and if that fails,
     nothing is touched. Then a journal, `.hearken-update-journal`, is put
     in the install, naming the backup and what the update adds,
     and the update is copied over the install, the program last: it is
     copied in beside the old one and renamed over it, so the old program
     stays whole until the very end. Only then is the journal removed. If
     the copy fails, or the script is stopped part-way (a power cut, the
     computer shutting down, the script killed), the journal is still
     there, and the next time the game starts, before it reads anything
     else, it puts the backup back exactly: each file is copied in beside
     the one it replaces and renamed over it, and what the update added is
     removed. A file that already matches its backup is left alone, so the
     running program is never renamed over (Windows refuses that); one the
     running game holds open is renamed aside first, and removed at a later
     start. If the program differs from its backup, the script got as far
     as renaming the new program in, so the update is whole and is kept.
     The player is told the update did not finish. Stopped again
     during that, it simply happens again at the next start. A folder that
     holds such a backup is kept for 30 days rather than one. The `saves`
     folder of a portable copy is never copied either way. On Windows the
     script also waits, up to a minute, for the program file to be free
     after the process has gone, and retries a locked file every two
     seconds for a minute (robocopy `/R:30 /W:2`, and the program's own
     copy 30 times) before it gives up. The script is started outside any
     job the game runs in, where Windows allows it, so a launcher closing
     the game's job does not stop it part-way. Each step, and robocopy's
     errors, go to `.hearken-update.log` in the game's folder; the next
     start copies that into the game's log and deletes it. On Windows the
     script uses robocopy, which refuses `\\?\` paths, so they are written
     in their plain form; a `%` in a path is doubled for cmd, and `$`,
     backticks, backslashes and quotes are escaped for sh.
   - **A Mac app**: the whole app is swapped. The new app is first copied
     in beside the old one (`My Game.app.update-new`), so a copy that fails
     or is stopped leaves the old app as it was. Then the old app is moved
     aside (`My Game.app.old`), the new one renamed into its place, the
     player's own files in an app made portable by hand moved into it (see
     [Portable and installed copies](#portable-and-installed-copies)), and
     the old one removed; if the rename fails, the old app is moved back.
     What goes wrong is written to `My Game.app.hearken-update.log` beside
     the app, never inside it, and the next start copies that into the
     game's log and deletes it. An
     app running from App Translocation (opened straight from a quarantined
     download) is never swapped: the player is told where the new one is
     saved instead.
   - **An AppImage**: the file itself is swapped, by copying the new one in
     beside it and renaming it over the old one. The mount it runs from is
     never touched. `hearken release` does not make AppImages; a game that
     ships one is updated this way.

## Portable and installed copies

A copy with `portable.txt` beside its program keeps its settings, saves and
log in a `saves` folder there; any other copy keeps them in the player's
user folder. An update never changes which one a copy is. Once the update
is unpacked, and before anything is swapped in, the marker in it is made to
match the player's own install:

- an installed copy gets no `portable.txt`, even when the archive has one;
- a portable copy stays portable: when the archive has no `portable.txt`
  of its own (or has something else under that name), the install's is
  copied into the update, so an app swapped whole, or an update installed
  by hand, is portable too.

The answer comes from the install alone, never from the manifest, the
archive or anything else downloaded, so a host or anyone between it and the
player cannot move a player's saves by changing the kind of archive. A
`saves` folder in an archive is never copied over a folder install's. A Mac
app is never portable as `hearken release` makes it. One made portable by
hand keeps `saves` beside its program inside the app (`Contents/MacOS`),
along with anything else the game or the player put there, such as
exported music or the file that vouches for sealed saves. The swap moves
`saves`, and every other file there that the new app does not have, into
the new app before the old one is removed. If any of them cannot be moved,
the ones already moved go back, the old app is put back in its place
exactly as it was, and the new one is removed; the next start says "The
last update could not be installed, so this version was kept, and your
saves are where they were." The next update tries again.

An old app (`My Game.app.old`) that still holds such files, because the
swap was stopped part-way or the old app could not be put back, is never
removed. An update finds it, changes nothing and opens the game again, and
every start tells the player where it is, until they have moved what they
need out of it and deleted it.

A `portable.txt` that is a link (on Linux or a Mac) is put into the update
as the same link, so copying the update in never writes through it to a
file outside the game.

Manifests and their names are unchanged: every copy asks for
`update-<channel>-<platform>.json`, which is always the game's usual kind.

## Accepted limits

- **Older copies apply an update as it is.** The update a copy installs
  is applied by the version it is running. A copy built with a Hearken
  that does not yet keep a copy's kind applies the archive as it is: it
  never removes `portable.txt`, but it adds one the archive has, so
  an installed copy of a game whose usual kind is portable (one whose
  player deleted `portable.txt`) turns portable on that update, and its
  earlier saves stay in the user's folder. Every update it installs after
  that keeps its kind. In the same way, a Mac app made portable by hand
  that runs such a Hearken removes the old app, and with it everything
  beside its program but `saves`, on its next update; a failed move of
  `saves` then keeps `My Game.app.old`, which that version removes on the
  update after. From the first update a newer Hearken installs, the rules
  above hold, for as long as every later release keeps a newer Hearken.
  `hearken release` refuses any release with `update = true`, of either
  kind, for a game with such a Hearken.
- **A release built some other way can still ship an older updater.** The
  check above is in `hearken release`. A developer who builds a release
  with an older Hearken command line tool, or archives and signs one by
  hand, can still ship an updater that does not keep a copy's kind, for
  example after pinning an old Hearken on a hotfix branch. Copies that
  install that release change kind as described above on the update after
  it. Only the developer, who holds the signing key, can do this, and
  nothing on a player's machine can tell an older updater from a newer one
  before it runs, so it is accepted.
- **A portable Mac app keeps files a release dropped.** Everything beside
  the program of an app made portable by hand that the new app lacks is
  treated as the player's and moved into it, so a file the game shipped
  in an earlier version and no longer ships stays there, as it does in a
  folder install. Such an app no longer matches its signature anyway,
  since the player added files to it. An installed app carries nothing
  over but a stray `saves` folder.
- **A linked `portable.txt` on Windows is copied over as a file.** Making
  a link there takes the player's own choice (and, on most systems,
  administrator rights or developer mode). The update's `portable.txt` is
  copied over it, which may write the shipped note into the file it leads
  to. The copy stays portable and its saves stay where they are. This is
  read, not tested, on Windows.
- **An AppImage is the kind its developer built.** It is swapped whole and
  runs from a read-only mount, so nothing can be added to it or taken out.
  `hearken release` makes none.

- **Whoever has the secret key can publish updates.** Anything it signs,
  every player's copy will install. Keep it out of the repository,
  back it up offline, and give CI only the secret it needs. There is no key
  rotation: a new key needs players to download a release by hand.
- **Freezing.** A host, or anyone between it and the player, can keep
  serving an old manifest, or none, or redirect the game to another HTTPS
  server that does. The game then offers nothing newer; it never installs
  anything older. Manifests carry no expiry.
- **Redirects are checked by address, not by where a name leads.** A
  redirect to a name (not an IP address) is followed even when that name
  resolves to the player's own network. Only a GET is sent, nothing the
  game reads from it is trusted unless it is signed, and an HTTPS server on
  the player's network would also need a certificate for that name.
- **The same version is never offered again.** Rebuilding `1.4.0` and
  publishing it under the same version reaches no one who has `1.4.0`; bump
  the version.
- **Moving from a beta to stable waits for a newer stable.** A player on
  `1.5.0-beta.2` who switches to stable is offered `1.5.0` once it is out,
  not `1.4.3`.
- **GitHub reads the newest 100 releases.** A channel whose last release is
  older than that is not found.
- **Files a release drops stay behind** in a folder install: the update is
  copied over the install, never mirrored, so the player's own files there
  are never deleted. (Putting back an unfinished update is exact; that is
  the one time files are removed, and only ones the update added.)
- **An unfinished update is put back by the old program.** The program is
  copied last, so after a stopped copy it is the old one, whole, but beside
  libraries and data that may already be new. A game whose old program
  cannot start with its next version's libraries (a changed DLL it loads
  before `run`) cannot put itself back; the player downloads it again.
  Data the game loads before calling `run` is read before the folder is
  put back; it is right from the next start.
- **A Mac app is missing for an instant.** Between moving the old app
  aside and renaming the new one into place, there is no app at its path.
  Stopped exactly there, `My Game.app.old` and `My Game.app.update-new`
  are left beside where it was, and the player renames one back by hand.
- **The backup is in the temporary folder.** A system that clears it at
  start (some Linux setups mount `/tmp` in memory) loses the backup along
  with an unfinished update; the game then says the update did not finish
  and could not be undone, and the player downloads it again.
- **Windows waits by process ID**, polling `tasklist` once a second. If the
  game's ID is taken by another process within that second, the script
  waits for that one too, up to five minutes.
- **Only whole files are kept.** A file that changed by one byte downloads
  in full; there are no binary deltas. Files under 64 KB always download,
  as does everything on Linux (a tar.gz cannot be read in parts). A
  stopped download starts again from the beginning.
- **A partial download that fails costs both.** The parts already fetched
  are thrown away and the whole archive downloads, so the player may get
  a little more than the archive's size. The offer gives the smaller
  size.
- **Finding the kept files reads them.** When the player chooses Check
  for updates and there is one, the check hashes each install file of
  64 KB or more that the update has at the same size, which on a big
  install takes a few seconds of disk work. It runs off the game loop, the
  screen says "Found an update. Checking which files you already have.",
  and Escape stops it. The check at start never does this: it only says
  whether there is an update, so a skipped version or a quiet game's
  check costs no more than the manifest. The offer at start, and choosing
  "Install version 1.4.0" in Settings after the check at start found one,
  only find the kept files of what it found, without asking for the
  update again, so the offer gives the smaller size. Several big files
  are hashed side by side. A GitHub release list is fetched once for a
  check that looks at several channels (it answers again for 30 seconds).
- **The partial download still takes the archive's size on disk.** It is
  put together in a file of the archive's full size (the gaps are sparse
  where the system allows), then unpacked as a whole one is.
- **Extended attributes are dropped** from a Mac app's files when it is
  unpacked. Hearken apps keep nothing there, and their code signature does
  not cover them.
- **Links in an update must point down** (no `..`). A Mac framework's usual
  links do; anything else is refused.
- **Free space is not checked first.** Unpacking can use up to 20 times
  the archive's size in the temporary folder before it is stopped. A disk
  that fills up stops the unpack with an error, the folder is removed, and
  the game is unchanged.
- **An update installed by hand** (the game cannot write to its own folder,
  or a Mac app runs translocated) is moved to the player's home folder and
  the temporary folder is cleared. If it cannot be moved there (no home
  folder, something of the same name already there, or an archive with no
  single top folder), it stays in the temporary folder, where the player is
  told to find it, and is removed a day later.
- **Anyone who can act as the player, or as an administrator, can change
  the game.** The updater keeps other users on the machine out of the
  update (see above), but a program running as the player can replace the
  install, the apply script or the temporary folder directly, with or
  without an update. That is outside what an updater can defend.

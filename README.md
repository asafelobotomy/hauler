# hauler

Fast, resumable downloads over parallel connections. Linux first.

Status: Phase 0 (engine and CLI), Phase 1 (daemon, API and queue) and Phase 2 (desktop app) are done. The browser extension comes next.

## Install for your user

```sh
scripts/install-user.sh
```

This builds release binaries into `~/.local/bin`, installs the systemd user units and adds Hauler to the app menu. `hauler.socket` starts `haulerd` the first time a client connects.

Building the desktop app needs Qt 6 (base and declarative), Kirigami, KItemModels and qqc2-desktop-style. On Arch and Manjaro, all of these come with Plasma.

## Desktop app

`hauler-desktop` is a Kirigami window onto the daemon. Closing it keeps downloads running, and its tray icon shows a small badge with how many are downloading.

- **List.** Shows every download with progress, speed, time left and connections. Filters are All, Active and Finished. Each row has pause, resume, open, open folder and remove; removing asks first, with an option to delete the file. Only files the download itself made are deleted: the finished file, or its `.part` and `.hauler` files.
- **Details.** Shows a live segment map of which byte ranges are done and which are being fetched. The speed limit and priority can be changed here.
- **Adding.** Several links at once, folder, file name, connections, speed limit, priority, and "add paused". Ctrl+N opens the dialog, Ctrl+V pastes links, and links can be dropped on the window. `hauler-desktop <url>…` opens the dialog with them filled in.
- **Settings.** Downloads at once, connections, total speed limit, folder, and whether to pause on metered connections.
- **Tray.** Hauler's own mark, a hand truck hauling a stack of downloads, drawn in the theme's text colour. Click to show or hide the window. The menu has Open Hauler, Hide Window, Add Download, pause all, resume all and quit. `--minimized` starts in the tray.
- **One app.** Starting Hauler again, from the menu or with links, shows the running window and hands it the links instead of opening a second app.
- **Notifications.** Only problems raise one: a download that fails, needs a login, or that oysterAV finds a threat in. Running and finished downloads stay quiet; their progress is in the window, the tray badge and uQ's Downloads island.

## Usage

Through the daemon, with a queue that survives restarts:

```sh
hauler add https://example.com/big.iso            # queue it; prints the id
hauler add -x 16 --limit 2M -p 5 <url> <url> ...  # 16 connections, 2 MiB/s cap, priority 5
hauler ls                                         # list downloads (alias of `list`)
hauler watch                                      # live view
hauler pause 3 | hauler resume 3 | hauler pause --all
hauler rm 3 --delete                              # remove, and delete its files
hauler limit 5M                                   # cap all downloads together; 0 removes it
hauler limit 1M --id 3                            # cap one download
hauler priority 3 10                              # higher runs first
hauler relink 3 <new-url>                         # a fresh link for an expired one; what was downloaded is kept
hauler add --again <url>                          # download an address again although its file is already here
hauler add <url> --mirror <url2> --mirror <url3>  # other links to the same file share the segments
echo "$PASS" | hauler login 3 -u me --remember     # the login a site asked for (401); --remember keeps it in the keyring
hauler config --max-active 5 --dir ~/Downloads --pause-on-metered false
hauler status
```

Tidying, safety and storage (each of these takes `--json`; the ones that delete take `--dry-run` too and print what would go):

```sh
hauler list --finished --json                     # the history, with where each file is and whether it is still there
hauler clear --state completed --older-than 30    # take finished downloads off the list (their files stay)
hauler clear --state failed --delete-files        # ... and delete the files too
hauler config show --json                         # every setting, with what each accepts
hauler config set history_days 30 --dry-run       # change one setting; --dry-run shows what it would remove
hauler forget-headers                             # drop the saved cookies of completed downloads
hauler storage --json                             # download folder, free space, what hauler's downloads take
hauler cleanup --dry-run                          # unfinished downloads nothing is working on and no queue entry owns
hauler scan --all                                 # have oysterAV scan every finished download; --wait stays for the verdicts
```

Settings, besides the ones above: `history_days` (forget finished downloads after this many days; 0 keeps them),
`scrub_headers` (drop a download's saved cookies and headers when it completes; on by default), `https_only` (refuse
http links, and downloads whose server redirects to http), and `min_free` (refuse a download that would leave less than
this much free on the disk, like `5G`; 0 is no reserve).

Download manager settings:

- `proxy`: empty follows the system (`https_proxy`, `all_proxy`, `no_proxy`), `none` goes direct, or an address like
  `socks5h://127.0.0.1:9050` or `http://user:pw@proxy:3128` (http, https, socks5, socks5h).
- `categories` (on): what you add goes to your Videos, Music, Pictures or Documents folder by file type. Anything else,
  and every hand-off from an app, goes to `download_dir`.
- `quiet_hours` (`23:00-07:00`, empty for none) and `quiet_limit`: during quiet hours every download is held to
  `quiet_limit`, or, at 0, what you add waits until they end. Downloads apps hand over still run.
- Adding an address whose earlier download is finished and still on disk is refused (`hauler add --again` repeats it);
  the browser's hand-off of such an address is answered with the download already there.
- `extract` (off): zip, 7z, rar and tar files you add are unpacked with `bsdtar` into a folder beside them once they
  finish, after oysterAV's scan when that is on (a flagged file is never unpacked). The archive stays.
- `when_done` (`suspend` or `poweroff`, empty for nothing): a minute after the last download finishes, with a
  notification first, hauler runs `systemctl suspend` or `poweroff` once and clears the setting. A download added
  meanwhile, or changing the setting, stops it.
- Mirrors are probed when the download starts; each one that serves the same size (and ETag, where both send one) with
  ranges gets segments, and a retry moves to the next address. Cookies and logins go only to their own origin.
- A server that answers 401 marks the download "needs a login". `hauler login` or Log In in the window gives it, and
  with remember it is kept with `secret-tool` (libsecret) for that host and used by itself next time.
- A relinked download keeps its bytes when the new address serves a file of the same size and, where both have one,
  the same ETag; otherwise it fails with "a different file" and the bytes stay for another try.

### Scanning with oysterAV

With [oysterAV](https://github.com/asafelobotomy/oysterAV) installed, `hauler config set scan_downloads on` has the
daemon run `oyst-cli scan <file> --ndjson` on each download as it completes (and `hauler scan <id>` does it on
request). The verdict (`clean`, `threat` with the threat's name, or `error`) is kept with the download, shows in
`hauler list`, the window, the uQ Settings page and a desktop notification, and survives restarts. Scanning only looks:
a flagged file stays where it is, and quarantining it is done in oysterAV. If oysterAV is busy with another job, hauler
asks again a few times.

### Downloads from other apps (hand-off)

Apps hand hauler their downloads instead of fetching them themselves, so every download is in one list, with
hauler's resume, speed limits and scans:

```sh
hauler fetch <url> --to ~/.local/share/app/core.so --from romforge [--checksum sha256:<hex>] [-H 'Name: value'] [--json]
```

The file ends up at exactly `--to` (an older file there is replaced). Hand-offs run in a lane of their own beside
`max_active` (up to 4 at once), so an app never waits behind a big download, and hauler's list shows which app each
came from. Exit codes: 0 the file is there; 1 it failed (it stays in hauler's list); 2 not taken (hauler isn't running
or hand-off is off for that source), so the app downloads it itself; 3 removed in hauler, so the app should give up.
Stopping `fetch` removes the download and its partial file, unless `--keep`. `--json` prints `added`, `progress`
(about once a second), then `done`, `failed`, `cancelled` or `not_taken` as JSON lines.

What you see is a setting for each kind of source: `handoff_apps` (default `headless`), `handoff_browser` (`headless`)
and `handoff_system` (`off`; Bindle turns it on for pacman and makepkg). Each is `off` (the source downloads by
itself), `headless` (quietly, in the list, the Downloads island and a notification), `window` (and the hauler window
opens) or, for the browser only, `ask`. They are in the window's Settings, the uQ Settings page and
`hauler config set handoff_apps window`.

`hauler curl` is curl for saving files: put it where a tool runs curl (pacman's `XferCommand`, makepkg's
`DLAGENTS`, scripts) and a plain download of one http(s) URL into a file goes through hauler, under the source
`--hauler-from NAME` (or `$HAULER_FROM`) names. Anything else (output to stdout, several URLs, uploads, other methods,
`-k`, options hauler doesn't know), and anything hauler doesn't take (no daemon, hand-off off), runs the real curl with
the arguments untouched, so it is always safe in curl's place. Run as root with no daemon of its own (pacman), the
engine downloads in that process. It answers with curl's codes: 0, 22 for a failed download, 42 for one removed in
hauler. Bindle's switch sets it up for pacman and makepkg; `/usr/bin/curl` itself is never replaced.

```sh
XferCommand = /usr/bin/hauler curl --hauler-from pacman -L -C - -f -o %o %u
DLAGENTS=('https::/usr/bin/hauler curl --hauler-from makepkg -qgb "" -fLC - --retry 3 --retry-delay 3 -o %o %u' ...)
```

### Downloads another program fetches (tracked)

Torrents (uQbit's qbittorrent-nox), videos (AV Morning Star's yt-dlp) and git clones (kyko's plugins) can't be fetched
by hauler, but they still show in its list, marked "uQbit via qbittorrent". Pause, resume and remove in hauler are
passed to the app, which does them; hauler never deletes their files. They are kept in memory only, with negative ids.
They follow `handoff_apps`: off, and apps keep them to themselves.

```sh
# Report progress as JSON lines; actions come back the same way.
hauler track pipe --from uqbit --via qbittorrent --url 'magnet:?…' --dir ~/Downloads [--name N] [--size BYTES] [--key HASH]
  stdin:  {"state":"running","received":123,"size":456,"speed":7,"name":"…"}   (state: running, paused, completed, failed)
  stdout: {"id":-1}, then {"action":"pause"|"resume"|"cancel"} when someone asks in hauler
# Or wrap the command: pause stops it (SIGSTOP), resume continues it, remove ends it.
hauler track run --from kyko --via git --url URL --dir DIR [--watch PATH] -- git clone URL DIR/name
```

`pipe` exits 2 when hauler doesn't take it (no daemon, hand-off off, or an older hauler without `track`): carry on
without it. Closing stdin before a finished state drops the download from the list; after a daemon restart the pipe
registers it again by itself. `run` always runs the command, and exits with its status.

### Browser downloads (Firefox, Chromium, Chrome, Brave, Vivaldi, Edge)

Hauler's extension (`browser/chromium`) hands each new download to hauler, as `handoff_browser` says: `headless`
and `window` take it (with the page's cookies, referrer and user agent), `ask` shows a notification with Hauler and
Browser buttons (in Firefox, whose notifications can't hold buttons, a small window), `off` leaves it to the browser. The browser's download is paused while hauler decides and is only
cancelled once hauler has added it. Downloads from private windows always stay in the browser.

No web store is involved. As root, `hauler browser install` packs the extension as a CRX signed with this machine's
own key (`/var/lib/hauler/browser`) and sets each installed browser's `ExtensionInstallForcelist` policy to that local
file; browsers add it when they next start, and the package refreshes it on update. Each user runs
`hauler browser connect` once so browsers that only look in the user's folder (Brave, Vivaldi, Edge) find the native
helper (`/usr/lib/hauler/native-host`, which runs `hauler native-host`). `hauler browser remove` and
`hauler browser disconnect` undo both; Bindle's "Browser downloads through hauler" module does all of it. A browser
reads one `ExtensionInstallForcelist`: if another policy file of yours sets it too, merge the two.

**It follows the setting.** Switching `handoff_browser` from `off` to anything else makes haulerd run
`pkexec /usr/lib/hauler/browser-sync on` (`hauler browser install`, then `connect` as you), and switching it to `off`
takes the extension out again. The polkit action `io.github.asafelobotomy.hauler.browser` lets administrators (wheel)
do this without a password, since the helper can do nothing else. Only a change of the setting acts, so an update never
adds the extension by itself. A pacman hook runs `hauler browser refresh` when a browser is installed or updated, so a
browser added later gets it too.

**Firefox.** The same extension with its own manifest (`browser/firefox`, id `hauler@asafelobotomy.github.io`) is packed
as an XPI. Arch's Firefox loads unsigned add-ons from its app folder, so `install` puts it in
`/usr/lib/firefox/browser/extensions/` and locks it on through `/etc/firefox/policies/policies.json`; the native helper
goes in `/usr/lib/mozilla/native-messaging-hosts/`. Forks (LibreWolf, Zen, Floorp, Waterfox, Developer Edition) refuse
unsigned add-ons, so they are skipped unless a Mozilla-signed `hauler.xpi` is shipped in `/usr/share/hauler/browser/`;
then every Firefox force-installs it by policy. Hauler writes a fork's `/etc/<name>/policies/policies.json` from the
fork's own distribution policies (a browser reads only one of the two), or only adds its entry to one you made.

Standalone, without the daemon:

```sh
hauler get -x 16 --checksum sha256:<hex> https://example.com/big.iso
```

Ctrl-C pauses `get`; running the same command again resumes it. Set `HAULER_LOG=debug` to see splits, restarts and retries.

## How downloads work

- **Probe.** A `Range: bytes=0-0` request gets the size, confirms range support, and records a strong `ETag` or `Last-Modified`.
- **Dynamic splitting.** The file starts as up to N equal segments. When a connection runs out of work, it takes the upper half of the segment with the most bytes left. The connection that owned that segment stops at the new boundary.
- **Slow-connection restarts.** A connection running below 0.3× the mean speed for 5 s gets reopened, because a new connection often takes a faster path through the CDN.
- **Crash-safe resume.** Data goes straight into one preallocated `<name>.part` file with positional writes. Every 2 s the engine syncs that data, then atomically replaces `<name>.hauler` with the progress of each segment. A crash, including `kill -9`, can lose a few seconds of progress, but it never records bytes as done before they are on disk.
- **Safe resume.** When the server gave an `ETag` or `Last-Modified`, every range request sends it in `If-Range`, and a resumed download compares it with the saved one; without either, only the size is compared. If the file changed on the server, the engine notices and starts over instead of mixing two versions. A download that fails its checksum starts over too when retried.
- **Speed limits.** Token buckets for each download and one shared bucket, all changeable while running. A limited connection stops reading, so TCP slows the server down too.
- **Retries.** Exponential backoff with jitter, honouring `Retry-After` up to 2 minutes, for timeouts, 408, 429 and 5xx responses.
- **Connection caps.** Some hosts allow only a few connections per client and redirect the rest to a "too many requests" page or answer 429 or 503. While other connections are still streaming, the turned-away ones drop out and the rest of the file is split among the ones that work. A download whose very first request is redirected to a web page (`game.7z` to `503.html`) is treated the same way: retried, never saved as the file.
- **No ranges?** Falls back to one connection, which cannot be resumed.

## The daemon

`haulerd` owns the queue and runs downloads with the engine.

- **API.** JSON-RPC 2.0, one JSON object per line, on `$XDG_RUNTIME_DIR/hauler/hauler.sock` (mode 0600). File permissions are the authentication. Methods and types are in `crates/hauler-ipc`. A `subscribe` call turns the connection into a stream of `event` notifications: task added, updated or removed, progress about once a second, settings, network.
- **Queue.** Up to `max_active` downloads run at once. Waiting downloads start by priority, then by the order they were added. Downloads that were running when the daemon stopped go back in the queue and resume on the next start. A download the server turns away for having too many connections goes back in the queue and is tried again after 30 s, then after longer waits up to 5 minutes; after 10 refusals in a row it fails.
- **Storage.** SQLite in WAL mode at `$XDG_STATE_HOME/hauler/hauler.db`. Per-segment progress stays in each download's `.hauler` file.
- **Sleep.** While anything downloads, the daemon holds a logind sleep inhibitor, visible in `systemd-inhibit --list`.
- **Network.** It follows NetworkManager. Downloads are held while offline, or on a metered connection unless `pause_on_metered` is off, and they resume by themselves.
- **Sandbox.** Under systemd, `haulerd` runs with no new privileges and a read-only system. Your home folder, removable drives and the temporary folders stay writable, because it saves where you tell it to; the folders that hold keys and sign-ins (`~/.ssh`, `~/.gnupg`, the keyring files, browser profiles, `gh`, cloud and Claude credentials) are hidden from it, and `~/.config`, your shell files and your unit, D-Bus and app entries are read-only. It can't open a Unix socket either, so your session is out of its reach: no D-Bus, no systemd, no compositor. A second, small process, `haulerd --session` (`hauler-session.service`), connects to haulerd and does what needs the session: the D-Bus interface, notifications, oysterAV's scans, the keyring, sleep and network state. haulerd can ask it for those and nothing else. What the sandbox does not stop: haulerd can still write files in your home folder outside the places named here.
- **Logs.** Under systemd they go to the journal (`journalctl --user -u hauler`). Started by the desktop app, they go to `$XDG_STATE_HOME/hauler/haulerd.log`, with the previous run's in `haulerd.log.old`. `HAULER_LOG=debug` shows more.
- **Session bus.** While it runs, its session process owns `org.hauler.Hauler1` on the session bus (see below).
- **Idle cost.** About 11 MB of memory, and no timers run while nothing is downloading.

## D-Bus and uQ

While `haulerd` runs it owns `org.hauler.Hauler1` on the session bus, for desktop shells and anything else that wants a quick look at the queue (`--no-system` turns this off):

- **`/org/hauler/Hauler1`, interface `org.hauler.Hauler1`.**
  - Properties `ActiveCount u` (running), `QueuedCount u` (queued or held for the network), `BytesDone t` and `BytesTotal t`, over the downloads that are running, queued or held. `BytesTotal` is 0 while any of their sizes is unknown. `PropertiesChanged` goes out at most once a second, with only what changed.
  - Methods `PauseAll()`, `ResumeAll()`, `Add(s url)`, `Queue() → a{sv}` and `Recent() → a{sv}`. `Add` checks the URL exactly as `hauler add` does and answers `InvalidArgs` for anything but an http or https URL. `Queue` returns up to 50 unfinished downloads keyed `"000"`, `"001"`… in queue order, each an `a{sv}` of `id`, `name`, `state`, `received`, `size` (0 when unknown) and `speed`. `Recent` returns the last five completed downloads the same way, newest first, each with `id`, `name`, `size`, `finished` (Unix seconds) and `harmful` (oysterAV found a threat).
  - Signal `Finished(s id, s name, b ok)` when a download completes (`ok`) or fails, and `Changed(s what)` when settings are saved (`"settings"`) or a download leaves the list (`"history"`).
- **`/org/uq/Launcher1`, interface `org.uq.Launcher1.Provider`.** A launcher query that is a whole http or https URL gets one row, "Download with hauler"; choosing it queues the URL.

Anyone on your session bus can call these, the same trust as the socket.

The desktop app follows uQ's theme by default: it reads `~/.local/state/uq/theme` (`kde/uq.colors` for the colours, `tokens.json` for the icon theme and font) at start and again whenever uQ applies a theme, so it needs no restart. Without uQ it keeps the system look.

`uq/` holds the files that plug hauler into the [uQ](https://github.com/asafelobotomy/uq) desktop: a Downloads widget for the bar, the launcher provider, a **Downloads** page in uQ Settings (queue, history, storage, security and preferences, with a plan shown before anything is deleted), and a D-Bus service file that starts `haulerd` through `hauler.service`. The page follows `Changed(s what)` (`"settings"` or `"history"`) and `Finished` on the same interface. The package installs them; they do nothing without uQ. See `uq/README.md`.

## Benchmarks

Measured with `scripts/bench.sh` against the local test server, which caps each connection's speed the way many servers and CDNs do. 16 connections each, Intel i5-8300H laptop, NVMe disk.

| Scenario | hauler | aria2c 1.37 |
| --- | --- | --- |
| 1 GiB, every connection 8 MiB/s | 13.2 s | 13.1 s |
| 1 GiB, every 3rd connection 10× slower | 17.9 s | 25.5 s |
| 10 GiB, 16 MiB/s, every 3rd connection 10× slower | 120.8 s | 259.3 s |
| 1 GiB, no cap (localhost, CPU-bound) | 1.8 s | 7.0 s |

With every connection equal, both tools are limited by the server. With uneven connections, hauler's dynamic splitting keeps every connection busy until the end. Real-world numbers depend on the server; these are a reproducible baseline, not a promise.

## Layout

| Crate | What it is |
| --- | --- |
| `crates/hauler-engine` | The library: probe, segment planner, downloader, resume state, speed limits |
| `crates/hauler-ipc` | API types and the async client for the daemon socket |
| `crates/hauler-daemon` | `haulerd`: queue, scheduler, SQLite store, RPC server, D-Bus integration |
| `crates/hauler-cli` | The `hauler` command |
| `crates/hauler-desktop` | `hauler-desktop`: Kirigami UI with a cxx-qt bridge to the daemon |
| `crates/hauler-testserver` | A throttled HTTP server with Range/ETag support, for tests and benchmarks |

## Testing

No source file (Rust, QML, C++ or shell) may be longer than 400 lines, counting every line; split a file that grows past that into modules along its natural seams. CI runs the check next to rustfmt and clippy:

```sh
scripts/check-loc.sh
```

```sh
cargo test
scripts/bench.sh 1024 8192 3 16    # size MiB, KiB/s per connection, slow every Nth, connections
```

To capture the desktop app's main view, a details dialog, the add dialog and settings, then the main view and details at a narrow width, without showing a window:

```sh
QT_QPA_PLATFORM=offscreen QT_QPA_PLATFORMTHEME=kde HAULER_DESKTOP_DEMO=/tmp/shot target/debug/hauler-desktop   # writes /tmp/shot-1.png … -6.png
```

`QT_QPA_PLATFORMTHEME=kde` gives offscreen shots Plasma's icons and colours. Offscreen, icons behind a dialog that covers them can show through; on screen they do not.

The tests cover:
- byte-exact downloads and checksum checks
- servers without range support
- pause and resume
- a file that changes on the server
- splitting around slow connections
- 50 downloads running in the daemon at once
- pause, resume and restarting the daemon mid-download
- priority order and the global speed limit
- API error handling
- hosts that cap connections: turned-away connections, a busy page instead of the file, and requeueing
- starting over after a checksum mismatch
- removing a download never deletes files it did not make
- handing links from a second launch of the desktop app to the first
- the session-bus interface and launcher provider on a private bus, including the once-a-second limit on `PropertiesChanged` and the `Changed` signal
- the guards behind the Security and Storage settings: https only (also after a redirect), a free-space reserve, forgetting saved cookies, and keeping the history for a number of days
- the Downloads page in uQ Settings: its logic and manifest (`node --test`), every tab against a fake `ctx` (`qmltestrunner`), and every command it declares against a real daemon (`cargo test -p hauler-cli --test uq_page`)

## Licence

The reusable libraries are dual-licensed MIT OR Apache-2.0, at your option, so other projects can embed them: `hauler-engine`, `hauler-ipc` and `hauler-testserver` ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)).

The applications are GPL-3.0-or-later: `haulerd` (`hauler-daemon`), the `hauler` CLI (`hauler-cli`) and the desktop app (`hauler-desktop`) ([COPYING](COPYING)).

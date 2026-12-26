# Nearby transfer (compatible with LocalSend)

Agreed with the owner on 2026-11-12, from the approved motion mockup. A photo taken on a phone shows up on the PC by itself: in the
station and in recent files. Glance speaks LocalSend's open protocol, so any phone or computer that has LocalSend can
send to it and receive from it without Glance's own app. Glance's Android app adds one thing LocalSend cannot do:
it sends each new photo by itself.

The mockup's defaults were kept, because the owner did not choose otherwise:
- Photos from one device within a minute of each other join one item.
- The edge notice is on.
- Auto-send includes screenshots.

## What it does (v1)

1. **Receive.** LocalSend senders find this PC under its name.
   - A device not trusted yet is asked about: a notice at the screen's edge names the device, the files and their
     sizes, with Accept and Refuse and a box "以后直接接收这台设备的文件".
   - A trusted device's files are taken without asking.
   - What comes lands in the station's own folder, marked as from the Internet (`Zone.Identifier`, ZoneId=3). It
     shows at the head of the station with the device's mark, and at the head of recent files with the device as
     its source.
2. **Notice.** With the panel closed, a notice slides out at the panel's edge: a request, then progress, then the
   picture. It is pressed to open the panel, or it goes back after 4 s. It never shows over a game.
3. **In the panel.** The station makes room at its head, the new item shows a ring of progress, and then the picture.
4. **Send.** While an item of the station is dragged, the devices seen nearby rise at the station's foot. Dropped on
   one, the item is sent. The device shows "等待对方接受", then a ring of progress, then a check. The item stays on
   the station.
5. **Android auto-send.** Glance's Android app has a switch, off by default: "新照片自动发到该电脑". With it on,
   each new photo (and screenshot) is sent to the paired PC within seconds, with no app open.
6. **Settings.** A page "附近传输":
   - receive on/off (off by default)
   - this PC's name
   - the trusted devices, each with a way to remove it
   - what to do with others: ask or refuse
   - the edge notice on/off
   - where files go (the station's folder)

7. **Words.** Text a device sends as a message (LocalSend's text) lands on the station as words: a web address alone
   as a link, other text as text, and text too long for the shelf as a saved text file that is still words. The
   notice shows the words themselves, two lines at most (a link without its scheme, the rest cut short with "…"),
   by a mark of text or of a link, "文字 · 来自 <device>" or "链接 · 来自 <device>" under them, and a button "复制" that
   copies all of them as the station does: it says "已复制" and the notice goes 1.2 s later, held while the pointer is
   on it (approved 2026-11-14, mockup Y2oGbrLvJWnZYVxTwiAhsP). Asking about a device not trusted shows the first
   words ("想发送一段文字", "想发送一个链接").
8. **Android, by hand.** The app sends chosen photos, videos and files, and what other apps share to it (words too),
   to a paired PC's station (approved 2026-11-13, mockup BBWmD378gVMdRXrA8hhj9H). See "Android, by hand" below.

Not yet: the reverse-download (browser) mode, a PIN of this PC's own, and the phone receiving from the PC (the
LocalSend app does that for now).

## The protocol (LocalSend v2, as the protocol document and the app's source say)

- **Discovery.** UDP multicast `224.0.0.167:53317`. An announcement is JSON:
  - `alias`, `version` "2.1", `deviceModel`, `deviceType`, `fingerprint`, `port`, `protocol` (`https`), `download`
    (false), `announce` (true)
  - A device that hears `announce: true` answers with `POST /api/localsend/v2/register` to the announcer, over the
    announcer's protocol and port, carrying its own info. Glance does the same both ways. It announces at start, on
    a network change, and when the send strip opens (a burst at 100, 500 and 2000 ms).
- **Endpoints served** (prefix `/api/localsend/v2`):
  - `POST register`: their info in, ours out.
  - `GET info`
  - `POST prepare-upload`: `{info, files: {id: {id, fileName, size, fileType, sha256?, preview?, metadata?}}}`.
    Answers:
    - `{sessionId, files: {id: token}}`
    - 204 nothing wanted
    - 403 refused
    - 409 another session is going
    - 429 too many asks
  - `POST upload?sessionId&fileId&token`: the raw body. Answers 403 for a bad token or address, 409 for another
    session, 422 when the sha256 does not match.
  - `POST cancel?sessionId`
- **TLS.** HTTPS with a self-signed certificate. Our `fingerprint` is the SHA-256 of the certificate's DER, in
  upper-case hex: LocalSend's sender pins it during the handshake (`PinnedServerCertVerifier`), so it must be exact.
  - The server asks for a client certificate but does not require one. When one is presented, its DER SHA-256 is
    the sender's verified fingerprint. LocalSend's newer Rust core sends one. Older senders do not.
  - The certificate is ECDSA P-256 made by `rcgen`, CN "Glance", effectively never expiring. Its key is kept in the
    helper's folder in the user's roaming profile.
- **Port.** 53317 when free, else a port of the system's choosing, announced. (A LocalSend app on this PC holds
  53317. Multicast is shared with `SO_REUSEADDR`.)
- **Sending.** We are a LocalSend client:
  - rustls, with our certificate as the client certificate, pinned to the device's announced fingerprint
  - `prepare-upload`, then one `upload` per file, streamed from disk
  - `cancel` when the user cancels: with the session's id once there is one; while the device's user is still asked
    (no session yet), without one, which LocalSend takes as the sender's from that address. The offer's own
    connection is then given up at once (`CancelIoEx` on its socket: shutting it down wakes no blocked read on
    Windows). This PC as a receiver does the same for a sender: a `cancel` without a session, from the address being
    asked about, takes the asking back from the notice.
  - a 401 to `prepare-upload` asks for the receiver's PIN: the state `pin {tried}` is told to Glance, which asks the
    user for it, and the offer is made again as `prepare-upload?pin=…`. A PIN not right is answered at once with 401
    again (`tried` counts them). One right is held for the device's user like any offer: "waiting" is told only once
    the device has held it for a second, so the notice stays while a PIN is tried.

## Trust

- A device is trusted by its fingerprint, never by its name or address. Trusted devices are kept in the helper's
  configuration (name shown, fingerprint, kind, when last seen). Glance's settings list and remove them by asking
  the helper, as they do for paired phones.
- **Verified** (a client certificate was presented): auto-accept is sound.
- **Claimed** (no client certificate, older LocalSend): the fingerprint in `info` is only what the sender says.
  Someone else on the same network could claim it (LocalSend's own "quick save for favorites" has that weakness).
  Such a device is never trusted: it is asked about each time, and the notice offers no trust for it. Its files,
  once taken, are handled as any: only in the station's folder, named by Glance, marked as from the Internet, and
  capped in size.
- **Glance's Android app** always presents its client certificate. Its fingerprint is told to the helper over the
  pairing channel (HMAC-signed with the phone's key), so the paired phone is trusted, verified, with no prompt.

## Processes

- **`glance-remote.exe`** (runs as the user, never elevated) stays the only process that opens a port. It gains the
  module `nearby`: discovery, the HTTPS server, the client, and the trusted list. It runs while the remote or nearby
  transfer is on (its task starts it at sign-in). Nearby on with the remote off starts it with phone control off.
  The firewall rule "Glance Nearby" is the helper's program-scoped rule: TCP from any address on its own ports
  53320–53329 (any address since adding by address, see "By address"), TCP from the local subnet on any other port
  (it receives on one of the system's where all of its own are taken), and UDP 53317 from the local subnet. The
  phones' port ("Glance Remote") takes TCP from any address and UDP from the local subnet (see "The remote's page
  and its addresses"). The sensors make both rules anew as they start, so an earlier Glance's rules become
  this one's. The uninstaller removes it with the remote's.
- **`glance.exe`** serves a named pipe `\\.\pipe\Glance.Nearby.<user SID>`:
  - DACL: the user and SYSTEM only. `PIPE_REJECT_REMOTE_CLIENTS`.
  - The helper connects and keeps the connection. Messages are JSON lines.
  - helper → Glance:
    - `ask {id, from, files[{name, size, type}]}`, which Glance answers with `answer {id, take, trust}` (60 s,
      else refused)
    - `coming {session, from, files}`
    - `progress {session, done, of}` (at most 10 a second)
    - `came {session, files[{file, name, size}]}`
    - `failed {session, why}`
    - `devices {devices, added}` (when either changes: the devices heard lately, and those added by address)
    - `me {port, addresses[{network, address}]}` (where other devices reach this PC, see "By address")
    - `added {job, outcome}` (how an `add` went, nothing where it was given up)
    - `sent {job, ...}` (progress and result of a send)
  - Glance → helper: `send {job, to, files[{path, name}]}` (a folder sent as its files, each named by its place in
    it, "folder/inner/file", as LocalSend names them), `cancel {job}` (a sending, or an adding given up),
    `pin {job, pin}`, `announce`, `add {job, address}`
  - Everything the helper says is data, checked: a `came` file must be a plain name, and the file must exist in the
    station folder.
- **Glance not running.** Unknown devices are refused, trusted ones taken. The helper writes each finished session
  to `Station\arrived\<session>.json`. Glance takes those in at start and deletes them.
- **Writing a file.** The helper writes it as `Station\<random>.part`. When it is whole (and its sha256 matches,
  where one was given), it is renamed to `<random>.<ext>` (the extension from the sent name: letters and digits
  only), and its mark of the web is written. The name it came with is kept only as the shown name, stripped of any
  path, and is never used as a path. Caps: each file 4 GB, and the session must fit in the drive's free space minus
  1 GB.

## Glance's side

- **Shelf.** `Item` gains `from: Option<Device>` (alias and kind) for the badge and the meta line. Arrivals from the
  same device within 60 s of the last one join that item (the files of one item). The station's room rules (expiry,
  room) apply as to anything kept.
- **Folders sent.** A file of a folder comes named by its place in it ("folder/inner/name", as LocalSend and Glance's
  app name them). The helper keeps that place (`nearby::shown_path`): each part cleaned as a name is, and a part
  that names no folder of its own ("", ".", "..") left out, so nothing reaches out of where it is put. On the shelf
  the files of one folder are one entry (`shelf::entries`): the tile is named after the folder and says "文件夹", the
  edge notice says "收到 n 个文件夹" (folders and files together: "n 项"). Given out (copied, opened, dragged off), the
  folder is made of hard links to the kept files, each in its place, under `named/<its first file>/<folder>`
  (`Folder::sent_folder`), so it goes with the item. Each file of it goes to recent files where it is in that folder.
  (Approved with the six kinds below, mockup 3qdZ2Lukg953DyDfq6mpyv.)
- **Recent files.** It leaves out `AppData`, so arrivals are added to it directly (`recent::came`) with the device
  as their source.
- **Edge notice.** A small layered window at the panel's edge, drawn in the skin like the plates. Its states:
  request, receiving, received. Pressed, it opens the panel, and the picture is carried to the station's head (the
  carry window used by drags). It is not shown while a game is in front.
  - Received, its picture is dragged off it into any program as a station's thing is (as the approved mockup
    shows): pressed, the plate is drawn at 0.97, and moved past the
    system's drag distance, the station gives the item (`station::drag_off`) and `carry` carries the picture as the
    notice drew it, its room left outlined (`view::paint_kept_room`). Taken, the files are copied and stay on the
    station, and the notice goes 1.2 s later. Not taken, the picture flies back and the notice stays its 4 s again.
    It stays out while pressed or carried.
- **Station tile.** It has a receiving state with a ring, and its picture comes in through the existing morph. The
  device's mark is a corner badge.
- **Send strip.** It shows during a drag that started on the station, over the station's foot, with the devices from
  the helper's list. Hovering one says "发送到 <name>" on the drag's plate. Dropping sends.
  - Each device is a drop target: a window of the station's thread over it (as the station's own catchers), up while
    the station's drag is under way. It sets the drop description on what is dragged, so the plate says it as it says
    Explorer's.
  - The drag ends taken; the station's thread sends what it gave. Words, links and pictures with no file are written
    as files first (as for a drag into a chat), in a folder of the sending's own, deleted as it ends.
  - The device shows "等待对方接受", a ring, then a tick (or what became of it). The strip goes down 1.1 s after the
    sending is over and the drag is over (2.4 s after one that did not go through).
  - While a sending waits on the device's user, asks for a PIN or goes, the pointer on its device shows a cross in its
    round and "取消发送" under it: pressed, the sending is cancelled ("已取消", the strip down 2.4 s later).
- **Outgoing PIN.** The device shows "需要 PIN 码" in the signal colour, and the edge notice (beside a panel up at
  its edge) asks for it: a padlock, "<device> 需要 PIN 码", a box that has the keys at once (its window taken to the
  front; no input method), what is sent under it, 取消 and 发送. Enter or 发送 gives it; while it is tried the box
  takes nothing more. Turned down, the box shakes (360 ms), what was written is chosen, and "PIN 码不正确" shows under
  it. Escape or 取消 cancels the sending. The PIN is used for that offer only and never kept.
- **Settings page "附近传输"** (its own page under 手机互联, the share icon), rows top to bottom:
  - 接收附近设备的文件: the switch (off by default). Turned through the sensors' process, as the remote is
    (`link::Switch::Nearby`, see `phone::set`): the helper told what it runs for (`remote on|off`, `nearby on|off`),
    the firewall rule "Glance Nearby" (TCP on any port for the helper's program, UDP 53317, local subnet only) added
    or removed beside "Glance Remote" as each is on, and the task kept while either is (run anew on every change:
    a running helper is stopped and waited for first, so it takes the flags as it starts). Without the sensors'
    process it is turned in Glance's own, as the remote is (the firewall then changed only where that has the rights).
  - 本机名称: a box with the name devices see (the computer's name by default). Pressed, it is written in
    place (the sensors' naming box: Enter or a press elsewhere keeps it, Escape leaves it). Named nothing or as the
    computer is, the alias is cleared. Kept by the helper (`nearby alias`), which says it from then on without a
    restart (`Receiver::me` reads it on each answer), and Glance has it announce itself at once.
  - 来自未信任设备的文件: 每次询问 / 一律拒绝 (`nearby others ask|refuse`, read live by the helper).
  - 在屏幕边缘提示: `Settings::nearby_notice`.
  - 保存位置: "中转站文件夹", with 打开文件夹.
  - 已信任的设备: each device with its kind's round icon. A paired phone's device says "已配对的 Glance 手机" and
    "随配对保留" (unpaired, it goes). Another says "电脑 · M月D日起信任" with 移除 (`nearby forget`). None trusted:
    a line on how one becomes trusted.
  - While receiving is off, every row under the switch is dimmed and does nothing.
  - The preview: a phone with LocalSend at its sending, listing the devices nearby as it would. This PC is first,
    under its name as it is being written, and only while it receives ("这台电脑已关闭接收，不在列表中" otherwise).
    Then the devices the helper has found.
  - The helper is asked in turn on one thread of the window's. Its answer is shown once all asked are answered
    (meanwhile, as changed). It is read again while the page shows, whenever its configuration has been written.
- **Room.** The station tells the helper the most one sending (and one file) may be: all the station may keep less
  what pinned things keep (`Shelf::room`), told whenever that changes (`nearby most`), in order, on a thread.

## Android

In the app's settings, under the name of the PC looked at (the mockup's "Glance 安卓应用 › 这台电脑"):
"新照片自动发到该电脑" (off), with "拍照后几秒内发出，无需打开本应用。只在与电脑处于同一网络时发送。", 包括截图 (on)
under it while it is on, then "新视频自动发到该电脑" (off), a switch of its own (owner, 2026-12-04: videos may be large and
are not always wanted), and, while either is on, 发送后显示提示 (on). One PC at a time is sent to: turned on for another,
it moves there with only what was turned on (the PC sent to now is named under the photos' switch). Turned off, what of
that kind waits is not sent. Both off, or that PC unpaired, it is off. (`AutoSend.kt`, `AutoSendCard.kt`.)

- **Turning it on.**
  - What is turned on is asked for (and the notice): `READ_MEDIA_IMAGES` or `READ_MEDIA_VIDEO` (Android 13
    on), `READ_EXTERNAL_STORAGE` before. Android 14's partial access is told apart (`READ_MEDIA_VISUAL_USER_SELECTED`
    granted alone): new ones would not be seen, so it is explained and not turned on. Refused: said so.
  - The PC is asked, signed, `GET /v1/nearby`. Off there: "该电脑尚未开启附近传输…" and it stays off. Not reached,
    or no longer paired: said so.
  - The phone's certificate is told it, `POST /v1/nearby/trust {fingerprint, alias}`: the PC trusts it while the
    phone is paired. The alias is the name the phone's user gave it (`Settings.Global.DEVICE_NAME`).
  - What was taken before is not sent.
  - Where the app is optimised for the battery, the system's own question is asked
    (`ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`): held in the background, its jobs do not run. Not let go, the card
    keeps a row "后台运行" saying photos go only once the app is opened, with "允许" to ask again.
  - Some systems keep a setting of their own and hold the app where it was let go (ColorOS: 耗电管理 › 完全允许后台行为),
    which no API tells. So it is seen as it happens: a camera photo found more than 60 s after it was added means the
    app was held (its watch is told within 8 s); one found in time with the app not in front means it is not (in front,
    its jobs run anyway, so that proves nothing). Videos do not count: one is added as it begins. Held, the row says
    the last photos went only once the app was opened, with "设置" opening the system's settings for the app. Opening
    the settings page looks at what came meanwhile, so it is known there at once.
- **Client certificate.** An EC P-256 key in the Android KeyStore (`glance-nearby`, never leaving it), with the
  self-signed certificate the key store makes for it (CN=Glance, 20 years). Fingerprint: SHA-256 of its DER, capital
  hex. Presented whenever the phone sends (`Own.Presenting`).
- **Noticing.** `PhotoWatch`, a `JobService` with content triggers on `MediaStore.Images` (and `Video`, with videos
  sent), descendants, 1.5 s update delay and 8 s at most (a burst is told as one). Re-armed each time it runs, and
  (with a look at what came meanwhile) as the phone starts, as the app is updated (`Booted`) and as it is opened:
  content-trigger jobs are not persisted, and an app stopped by its user loses its jobs.
- **Queueing** (`AutoSend.look`). What was added (by `DATE_ADDED`) since a day before the last look of its kind
  (pictures and videos each have their own: one may be readable while the other is not), not before
  turning on nor before videos were turned on, and not seen yet, is looked at once and remembered as seen (forgotten
  once older than the next look goes back to). It is queued where it is the camera's (`RELATIVE_PATH` under `DCIM/`,
  below Android 10 its path) or a screen's capture ("screen" in its folder: `DCIM/Screenshots`,
  `Pictures/Screenshots`, screen recordings; below Android 10 its bucket's name) and screenshots are sent.
  - What the system still has pending (being written) is not seen till it is published, which notices it again.
    Seen by date rather than by id, it is not missed for being numbered before something published sooner, and the
    day before the last look covers what was pending through it.
  - However long no look ran (the phone kept from it), the next goes back to the last.
  - Without access to all photos (taken away in the system's settings, or only some given), nothing is looked at and
    nothing sent: the queue is kept, and once access is back what came meanwhile is found. The settings say it is
    paused.
- **Sending** (`PhotoSend`). A persisted job, on an unmetered network, backoff exponential from 30 s. What waits goes
  as one sending, and what is queued meanwhile goes after it in the same run.
  - One run at a time sends: it is taken up as its job starts (before its thread does anything, so a late thread of
    a stopped run cannot take it back), and a look queues and schedules the job only where no run is sending (under
    the same lock), so a running one is never replaced; a run with nothing left lets go in the same
    step it finds so. Turning off, or on for another PC, stops the run (it cancels its sending).
  - What was deleted since, or is in the trash, leaves the queue. The PC is asked where it receives (`/v1/nearby`:
    port, its certificate's fingerprint, and the most it takes: `most_file`, `most_sending`, from the station's room
    and the drive's, and `most_files`, as the helper refuses beyond them). Not answered, or answered unsigned (another machine at its
    old address), it is looked for on the network (the remote's `Pc.find`, the address kept). The job never turns
    sending off by itself.
  - What fits in that is offered, in order. What does not waits till the PC has room.
  - LocalSend v2 over HTTPS: the PC pinned to the fingerprint it said, the phone's certificate presented, one request
    per connection. `prepare-upload` (info: the alias, version 2.1, `deviceModel`, `mobile`, the fingerprint, https),
    then each file's `upload`, streamed at its length.
  - 204: nothing wanted. Refused by its user (403 "refused", or "not taken from devices not trusted"), or a PIN wanted
    (401, which Glance never wants): given up. Anything else (403 for room since it said, 409 busy), or not reached:
    tried again later.
  - Each file leaves the queue as soon as the PC took it. One that fails cancels the sending (`/cancel`): the PC
    keeps what it took, and the rest is offered again later.
- **The notice.** "已发到 <PC>" ("已将 N 项发到 <PC>", as many as went), a quiet notification that goes by itself after 6 s, where the
  notice is on and notifications are allowed.

### Android, by hand

Two ways in: a tile "发送文件" on a PC's page, and the system's share sheet, where Glance takes `SEND` and
`SEND_MULTIPLE` of any type (words: `EXTRA_TEXT` where nothing else is shared).

The tile opens a sheet of the six kinds LocalSend's Android app sends, three to a row in its order (approved
2026-11-13, mockup 3qdZ2Lukg953DyDfq6mpyv, `Kinds.kt`). Each sends as it is chosen: there is no list to gather into.

- **文件 and 照片和视频.** The system's document and photo pickers, any number.
- **剪贴板.** Read once as it is chosen (Android says so in its own toast), shown before it goes with
  "剪贴板中可能有密码等私密内容，发送前请确认。". Words or a link go as words. A picture alone is copied into the app's
  cache as "剪贴板_<yyyy-MM-dd_HH-mm>.<its type>" and goes as that file (the clipboard may change before it is sent).
  Files go as files. Nothing on it: "剪贴板中没有内容".
- **文字.** Typed on a sheet over the keyboard, counted ("n 字"), "发送" faded while there is nothing.
- **文件夹.** The system's folder picker (`OpenDocumentTree`, no storage permission). All of it is read through the
  tree (each folder's files before the folders in it, by name) and shown: its name, "n 个文件 · m 个子文件夹 · size",
  the first four by their place in it, the rest counted. Each file goes named "folder/inner/name". The service is
  given the tree with prefix leave to read (not each file: a large folder would not fit in an intent), again on a
  retry.
- **应用.** A page of its own (`AppsActivity`), as a dialog lay under the gesture bar and the keyboard: search, "显示系统
  应用" (off), a box for each app, "发送 n 个应用 · size" at the foot. Listing needs `QUERY_ALL_PACKAGES`. An app goes as
  "<name> <version>.apk", one split into parts ("由 n 个安装包组成") as all of them in a folder "<name> <version>/". The
  packages are files any app reads, sent by their paths. Only paired PCs are sent to, trusted by the certificate told over the
pairing (the tile's sending tells it again each time, so a PC sent to by hand never asks). (`Hand.kt`,
`HandSheet.kt`, `Nearby.kt`, which auto-send uses too.)

- **Which PC.** On a PC's page, that one. Shared from another app (`ShareActivity`, over that app, its own task): the
  one paired, or, with several, a sheet "发送到" listing them, each reached first (`/v1/nearby`): the one sent to last
  first, the others as they were paired, those not reached or not receiving dimmed where they are and not to be chosen
  (no row moves while the sheet is open: it would move from under the finger). None paired: said so.
- **One at a time.** A handing goes on in a foreground service (`HandService`, type dataSync), so it goes on when the
  app is left: its notification says how far ("正在发送到 <PC>", n / m, bytes). Another shared meanwhile is told to
  wait ("正在发送其他内容"), and the tile shows the one going on.
- **Reading.** Each thing by its name, type and size as its provider says them (`OpenableColumns`), else as its file
  is, and where neither is known, it is read once into the app's cache and sent from there. Words go as LocalSend's
  message: one text "file" with the words as its preview, answered 204, nothing uploaded.
- **Sending.** The PC is reached (looked for where it moved), off there: "<PC> 未开启附近传输" with how to turn it
  on. A file larger than `most_file`, or all of them more than `most_sending`: said so, nothing sent. Then as many
  as `most_files` at a time, each file's bytes counted as they go. 409 (the PC receiving another, auto-send's
  among them): "正在等待 <PC> 完成其他接收", tried again every 2 s for up to 2 minutes.
- **The sheet.** What goes (four listed, their pictures where they are photos or videos, the rest counted), each
  with its bar, n / m and bytes under them, and "取消". All there: a tick, "已放入中转站" and what went where, gone by
  itself 2 s later. Put away while it goes, it goes on, and opening its notification brings it back.
- **Short.** "已发送 n 个，m 个未能发送" (or "未能发送到 <PC>") and why: not reached, broken off, the PC busy too long,
  no room, too large, unreadable, refused. "重试" (where trying again may go) sends only what the PC does not have.
  Told in a notification too where the app is not in front ("未能全部发送到 <PC>"), as all there is
  ("已发送到 <PC>", gone after 6 s).

Delivery is "within seconds when the phone and PC are on the same network". Doze may delay it, and away from the
PC's network the backoff grows (a photo taken back on it sends what waits at once).

Seen on an OPPO Find N6 (ColorOS 17, 2026-11-12): with the app optimised for the battery, its process is frozen in
the background (the log's `Hans ... blackList` holds its uid), and the content-trigger job, every constraint met, is
never made ready (`Restricted due to: unknown:104`, then `Ready: false` with each flag true) till the app is opened,
when the photo goes at once. Hence the question above.

## By address (2026-11-27)

Campus networks rarely pass multicast between their subnets, so two PCs on one campus do not find each other nearby.
Knowing the other's address, either adds it by hand. Hole punching was looked at and left: it always needs a public
rendezvous (EasyTier, iroh and libp2p all keep public nodes) and fails on symmetric NAT. IPv6 needs none: campus
networks (CERNET's `2001:da8::/32`) give global addresses with no address translation, so the IPv6 address is
recommended. Not solved: Wi-Fi client isolation, a dorm router passing no IPv6, NAT66 at a campus edge.

- **Listening.** The helper listens on `[::]` with `IPV6_V6ONLY` off (IPv4 arrives mapped, read canonical), on
  the first free of 53320–53329, else on a port of the system's (reached then from the local subnet alone). The phone's server binds the wildcard (dual-stack already).
- **Addresses told.** Per network that has a gateway (WSL's and Hyper-V's own networks have none and are left out),
  its IPv6 address meant to last (global `2000::/3`, DAD preferred, by hand or DHCP first, then one made of the
  card's address, then the longest valid: never a privacy address), then its IPv4 ones. Glance devices say them in
  `info`/`register` as `addresses: ["[2001:da8::1]:53320", "10.0.0.2:53320"]`, so each keeps all of the other's.
  The phone tells its Wi-Fi and Ethernet ones (LinkAddress flags: not temporary, not deprecated).
- **Adding.** An address typed (IPv4 or IPv6, a port or not, brackets or not, nothing looked up) is tried on the port
  given, else 53320 then 53317, stopping at the first that answers anything. Over HTTPS with any certificate taken,
  its fingerprint kept: `GET /info` must name that fingerprint (else it is no LocalSend device). Where no TLS
  handshake is made (an alert, or the connection dropped, as Dart's plain server does), plain HTTP and the
  fingerprint as said. Then this PC itself is refused, the device registered with (it
  finds this PC as one announced), and kept (`nearby.added` in the helper's config: fingerprint, alias, model, kind,
  glance, https, addresses, since) unless known already (found, added, a paired phone). Outcomes: `added
  {fingerprint, known}`, `not_an_address`, `unreachable`, `not_local_send`, `itself`.
- **Staying found.** Every 60 s (and on `announce`) each device added is registered with, at its addresses in order
  till one answers (FRESH is 180 s). A device added is updated only from proven contacts (a certificate presented, or
  reached pinned): the address it spoke from first, then those it tells, then those known before, 8 at most. What a
  device only says moves nothing.
- **Known by its certificate.** A device added over HTTPS, or heard proven lately (a certificate presented, or
  reached pinned), is moved only by proof. What anyone only says of it (a multicast announcement, a register with no
  certificate) is not taken from elsewhere or as speaking plain HTTP: files would go to whoever said so. Said from
  where it was proven, as it spoke there, it keeps it heard.
- **Gone quiet.** Every 10 s the devices not heard for 180 s are let go and Glance told (an added one then shows
  未连接). The phone does the same.
- **Giving up.** Closing the box (取消, Esc, another page, the window closed) while it tries gives the adding up:
  `cancel {job}`, nothing kept, no device told. The helper gone meanwhile, the adding is told as not reached.
- **Adding is not trusting.** What a device added sends is asked about as any other's.
- **PC.** 附近传输 has 本机地址 under 接收附近设备的文件 ("其他设备在附近列表中找不到本机时，可输入以下地址添加。跨网段
  连接时，优先使用 IPv6 地址"), a row per address (the address whole, "以太网 · IPv6" under it, 复制 → 已复制 for
  2 s), the port shown only where it is neither 53320 nor 53317. The pane's "附近的设备" heading has a plus ("按地址添加" as the pointer
  rests on it) beside refresh, opening a box: "输入对方的 IP 地址", "对方的地址显示在其 Glance 设置的“附近传输”页面中",
  取消/添加. Tried: "正在连接 X", the field and 添加 greyed. Outcomes: the box closes and the card opens into the
  list, ringing, or "此设备已在列表中" (its card rings), "IP 地址格式不正确", "该地址为本机地址", or "无法连接到 X" with
  "请确认对方已开启“接收附近设备的文件”，或改用对方的 IPv6 地址" (no LocalSend there says the same). A card of a
  device added says its address ("Glance · Windows · 2001:da8::1c"), and "未连接" while it does not answer (Station's
  发送到 too). 设备 has a group "按地址添加的设备" with 移除.
- **Phone.** "按地址添加" ends the list of devices to send to (a dialog, "IPv4 或 IPv6 地址", the same outcomes).
  Devices added not answering are listed as 未连接. The nearby card lists 本机地址 rows with 复制 (the port given
  where the phone receives on another than 53317, read again as networks change), and 设备 lists those added with
  移除. The dialog closed while it tries gives the adding up.

## Order of work

1. The helper:
   - certificate
   - HTTPS server and the endpoints
   - multicast
   - client
   - trust
   - tests: a LocalSend-like client and server in the tests, both ways, over TLS with and without a client
     certificate
2. The pipe and the arrivals, into the shelf and recent files.
3. The tile's receiving state and the insertion.
4. The edge notice.
5. The send strip and sending.
6. The settings page, the firewall and the task.
7. Android: auto-send, certificate, settings.
8. A live test with the owner's phone (LocalSend and Glance's app), and an iPhone if one is at hand.

## After the design review (2026-11-12)

Taken:
- **Trust is only ever verified.**
  - A device is trusted only by a certificate it presented. LocalSend 1.17 and later present one, and so does
    Glance's app.
  - A sender that presents none is asked about every time, without the "trust" box.
  - A device trusted by its certificate is never taken on a fingerprint it only says.
- **Port.** Glance's own HTTPS port is a stable one of its own, 53320 (another, chosen by the system, if that is
  taken), so a LocalSend app started later still gets 53317. The multicast port stays 53317, shared.
- **The pipe** is made as `src/link.rs` makes the sensors' pipes:
  - SDDL for the user and SYSTEM only, with a medium label
  - `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`
  - each side checks the other's program (Glance: the client is `glance-remote.exe` beside it; the helper: the
    server is `glance.exe` beside it)
  - messages bounded in size
- **Arrivals are journalled.**
  - Every receiving that ends writes a receipt (`receipts/<session>.json`) beside the inbox, in the helper's
    local folder, before Glance is told.
  - Each file is written down as it comes whole (`receipts/<session>.coming`), before its sender is told so. Where the
    helper ends before the sending does, the next one writes the receipt of what came from it.
  - Glance imports a receipt idempotently, by session and file. It deletes the receipt only after the shelf (and
    recent files) are saved.
  - The pipe message is only a nudge to import now.
- **Adopting a file.** Glance opens the inbox file by handle, without following reparse points, and checks it is a
  plain file with one link. It renames it into the station's folder by that handle, under Glance's own name.
  Internal names (`station.json`, `named`) can never be produced, because Glance names the file.
- **Writing a file.**
  - The mark of the web goes on the `.part` before it is renamed. If it cannot be written, the file is refused.
  - Partials left by an ended helper are deleted at start.
  - Received sessions idle for 60 s are given up by a timer, not only by the next offer.
- **Size.** The station's size limit bounds what is offered: Glance keeps the most one file may be, and the most a
  receiving may be, in the helper's configuration. An offer larger than the station can hold is refused (403) up
  front.
- **`stays_here`.** Items that may not leave this PC are never sent. A drag including one shows the devices dimmed,
  with the plate saying why.
- **Send leases.** A send job holds its station files (as a drag does) until it ends, including when the helper
  goes away.
- **Lifecycle.** Separate flags (remote, nearby) in the helper's configuration. The task and the firewall rule come
  from their union. The phone-control endpoints answer only with the remote on. The signed status and discovery
  stay available to the paired app in nearby-only mode.
- **Android.**
  - Media permission is asked when auto-send is turned on: full, partial (Android 14 selected photos: explained,
    and auto-send not possible) or denied.
  - A durable per-photo queue, separate from the content trigger, re-armed at boot.
  - Retries with backoff. The cursor advances only on an acknowledged upload. Delivery is stated as "within
    seconds when the phone and PC are on the same network". Doze may delay it.
  - Below API 29 (no `RELATIVE_PATH`), screenshots are told by their bucket name.
- **Outgoing PIN.** A 401 when sending asks the user for the receiver's PIN in the notice, and retries.

Left as they are: the register flow and the version string ("2.1", which current senders accept; register answers
lack port and protocol, so the announcement's are kept).

## Both ways (approved 2026-11-14)

The owner approved two mockups the same evening: sending from the PC to any device
(v3) and the settings split by "who" and "what" (v3). Every Glance PC and every Glance phone is a whole LocalSend
device: PC to phone, PC to PC and phone to phone all go. Decided with the owner: the phone receives in the background
only where its user turns that on (off by default), and turning it on asks the system not to optimise the app for
the battery.

### Who is who

- **Paired** (a Glance phone, by the pairing code): it may control this PC, and its files are taken without asking.
  Pairing includes trust. Each paired phone has two switches, both on as it pairs:
  - 控制本机: screens, lights, volume, brightness and the power mode. Off, the phone only reads how the PC is (the
    helper answers its state, and refuses every control with 403).
  - 直接接收文件: off, what it sends is asked about like any device's.
- **Trusted** (any LocalSend device, another Glance PC among them): only its files are taken without asking. A PC is
  never paired with a PC (the remote is for phones). A device becomes trusted by "以后直接接收这台设备的文件" as it
  sends, or by "信任" in the list of devices found nearby: the helper then reaches it (`/api/localsend/v2/info`,
  pinned to the fingerprint it announced: the handshake proves it holds that certificate) and trusts that
  fingerprint. What it sends later is taken only on that certificate presented, as before.
- **This PC's name** is one: what the phone shows and what LocalSend devices see (`Config::name`). The nearby alias
  kept so far becomes it once, and is dropped.

### Pairing code

One code for the app and for a phone's camera: the remote's page with the key after the `#`,
`http://<address>:<port>/#k=<key>&n=<name>` (the name escaped). A browser opens the page and pairs by the key, as the
web pairing did. The app takes such a link as it took `glance://pair?h&p&k&n` (still read, for older PCs): the
address and port from the link, the key and name from after the `#`. The page has "下载 Glance APP" for Android phones
(glancepc.com/app). The app's own download code is on the 设备 page's stage, under 下载 APP.

### Settings (PC)

Pages: 布局, 外观, 监控, 工作台, 音乐, **设备**, **手机遥控** (was 手机互联), **附近传输**, 通用.

The 设备 and 附近传输 pages were redone on 2026-11-15 to the rest of settings' look (the approved
mockup's artboards 设备 and 附近传输): cards as wide as the other pages'
(no page of one wide column), the stage on the right, cards that open as the modules' do, no round icon plates or tag
pills, groups named without counts, no paragraphs of notes under the lists.

- **设备**, its list:
  - 本机名称 ("在手机和附近设备上显示"): the box, as nearby's was, now for both.
  - 已配对的手机: paired phones (and phones paired by the web page), "还没有配对的手机" where none are. Each a card as a
    module's: its icon where a module's grip is, its name, and under it what it is and may do in one line ("Glance 手机 ·
    可控制本机 · 直接接收文件", "网页 · 仅查看状态"). The whole row opens it (the chevron turns over, the card slides
    open in 240 ms), several may be open. Inside, under hairlines across the card, words where a module's items' are:
    控制本机 and 直接接收文件 with their switches, and 解除配对 ("解除后，该手机需重新添加才能使用") with its button,
    which asks first ("解除与“X”的配对？" "解除后，该手机不能再控制本机，发来的文件也需要重新确认。如需重新使用，
    请再次添加手机。"). The switches and the button stand in the column every row's buttons do (the card's right less
    its inset). A web-paired phone has the files switch too (its page sends: see "The remote's page" below).
  - 已信任的设备 (only where there are any): "LocalSend · 直接接收文件 · M月D日起" / "Glance 电脑 · …", with 移除, without
    asking (it is asked about again when it sends).
  - 附近发现的设备: what discovery found that is neither: "Glance 手机 · Xiaomi。信任后，它发来的文件直接接收", with 信任.
    None: "附近没有发现其他设备".
- **设备**, its stage: "添加手机", "配对后，手机可控制本机，发来的文件也直接接收", a card with 配对码 | 下载 APP.
  - 配对码: the code always shown while the page is (no button to show it), "X 分 XX 秒后刷新" and
    "一部手机配对后立即刷新，离开此页后失效", then the two ways ("安卓手机 / 在 Glance APP 中点“添加电脑”扫描",
    "iPhone 或未装 APP 的手机 / 用相机扫描，在浏览器中打开遥控页面，可添加到主屏幕"; where this PC has an IPv6 address
    beside its IPv4 one, the iPhone's name has IPv4 | IPv6 at its end, or under it where the two do not fit, choosing
    the address the code opens the page at, and its words end "手机与电脑不在同一网段时，改用 IPv6 后再扫描"). Neither helper running: "请先开启
    “手机遥控”或“附近传输”，再添加手机" in the code's square. Not made: "未能生成配对码" with 重试.
  - The offer's life (`Ui::keep_offer`): offered as the page shows with a helper running; offered anew once it has
    lasted ten minutes (`phone::OFFER_LASTS`, the helper's `OFFERED_FOR`) or as a phone takes it (the phone appears in
    the list, the code is replaced at once); the one before is withdrawn first. Leaving the page, the helpers both
    stopping, or the window closing withdraws it (`glance-remote pair withdraw <id>`; `pair cells` says the offer's id
    on its first line). An offer a phone has taken is that phone's and stays.
  - 下载 APP: the code of glancepc.com/app, "glancepc.com/app", "安卓手机 / 扫描下载 Glance APP，装好后在“配对码”中添加",
    "iPhone / 无需安装，扫配对码即可在浏览器中使用".
  - Where the window is short, the gaps halve and the code's square shrinks (to 150 at least), so all of it shows.
- **手机遥控**: 开启手机遥控, RGB 灯光控制, 内存灯光控制, 关屏时保持显示器连接, then "已配对 n 部手机" with 管理设备
  (to 设备). The phone preview stays.
- **附近传输**: 接收附近设备的文件, 来自未信任设备的文件, 在屏幕边缘提示, 保存位置, then "已信任 n 台设备" with 管理设备.
  - 接收附近设备的文件: "兼容 LocalSend 的设备可将文件发到这台电脑，在附近设备上显示为 <name>" (the name changed on 设备).
  - 保存位置: 中转站 ("放入中转站，按其保留期限清理") or 选择文件夹… (the system's folder picker).
    A folder chosen: "以原名存入此文件夹。中转站中同时列出，移除或到期只去掉那一项，文件保留", with 打开. The files are
    adopted into that folder under the names they came with (made plain names, a folder's inner places kept, "name (1)"
    where taken), and the station's item points at them as a `Files` item does (not kept: removing or expiry leaves
    them). The station's room no longer bounds what is offered then: the folder's drive does (its free space less 1 GB).
  - The preview is replaced by **发送** (below).

### Sending from the PC

- **发送** (the right of 附近传输, "选择内容，再选择要发送到的设备"), on the window's ground as the list's rows are, top
  to bottom:
  - four tiles (cards 92 tall, the icon 24 in the accent over the name): 文件, 文件夹, 文字, 剪贴板
  - the box words are written in, while they are
  - a card: "已选择 n 项 · size" (or "还没有选择内容") over "也可以把文件从资源管理器拖到这里" (or, for a while, what a
    press said: "剪贴板中没有内容"…), 清除; each item under a hairline (its icon where a module's grip is, its name, its
    size, a quiet ×), "另有 n 项"
  - "附近的设备" as the list's groups are, with a refresh icon
  - a card for each device (below)
  - 文件 and 文件夹: the system's pickers (several files at once). Files or folders dropped on the pane from Explorer
    join too ("松开以添加到发送" over the pane while they are over it).
  - 文字: a box opens in the pane (no window), "输入要发送的文字", "n 字", 取消 and 添加.
  - 剪贴板: read once as it is pressed: words go as words, a picture as a PNG, files as those files, nothing:
    "剪贴板中没有内容".
  - What is chosen stays after a sending, to send it to another device. 清除 or × take it away. Four are listed,
    the rest counted ("另有 n 项"). The pane scrolls by the wheel where it is taller than the window (its bar in the
    room right of it). Words being written stay as the window loses the front, and are put by as the page
    is left (written on as 文字 is pressed again).
  - Drops reach the pane through the station's catchers (the settings' thread cannot take OLE drops): the window
    tells the station where the pane is as it draws it, and a catcher over it takes what is let go.
  - The devices: paired phones first, then Glance PCs and other LocalSend devices found. Each card: its icon, its
    name, "已配对的手机" / "Glance · Windows" / "LocalSend · iPadOS", and 发送 at its right (greyed with nothing chosen,
    or where the device does not receive). Sending: "等待对方接受" or the percent with a quiet ×, a 3 DIP bar in the
    accent along the card's foot (the card's own shape), "已发送" with a tick in the accent; after 4 s 发送 again. A
    paired phone of the app is sent to found or not (see "Held for a phone"): "等待手机接收" while it is held.
- **Explorer's 发送到**: a shortcut "Glance 附近传输" ("Glance Nearby" in English) in the installing user's SendTo
  folder (made by the installer, removed by the uninstaller), running `glance.exe --send <paths…>`: settings open at
  附近传输 with those in 已选择. A Glance running already is given the paths by `WM_COPYDATA` to its tray window.
- **The workbench**: 最近复制, 最近文件 and 中转站 each have "发送到" in their menu (several chosen: all of them), with a
  submenu of every device that can be sent to, paired first, those not reached dimmed with why. (The menu gains
  submenus for this.) A copied item goes as the clipboard does: words, a picture as PNG, files.
  - As built: the row sits above the menu's rule (above 移除 or 不再列出这个文件夹). Each device has its kind's icon,
    its name and a line under it: "已配对的手机", "Glance · <model>" or "LocalSend · <model>". Dimmed rows are
    "未连接" (a device added by its address that does not answer), "正在发送" (a sending to it under way) and
    "正在查找附近的设备" (none found yet). A paired phone of the app is never dimmed (see "Held for a phone"). Something that may not leave this PC dims the row itself: "此内容不可发送到其他设备".
  - The list follows the devices as they are found while the menu is up. A choice in the submenu is told after all
    the menu's own rows (`Menu::sub_choice`).
  - Choosing a device sends through the station's thread (`Ask::SendTo`), its own files held till the sending is over.
    The strip rises to show it, as a drop on it does.
  - The devices are known from the helper's file (paired phones, and the certificates they told) and from discovery,
    one list for the menus and the 发送 pane (`nearby::targets`).
- **Dragging**: a drag from any of the three, or of files from Explorer over the panel, raises "发送到" at the panel's
  foot (the station's strip, moved to the panel and made common): the devices across, dropped on one, sent, its ring
  of progress, the strip down 1.1 s after. Never there otherwise.
  - As built: an Explorer drag counts from the moment the station's catchers see it over a lane, and ends when no
    drag is seen any more. A drop on a device reads what it gives as a drop on the station does, and sends it.
  - A device being sent to takes nothing more till its sending is over ("正在发送，请稍候" on what is dragged).
- **Sending while not receiving**: allowed. The helper runs for it (started as it is wanted, the firewall rule with
  it) and announces itself to find devices. While receiving is off it answers `register` and `info` but refuses
  every `prepare-upload` (403). Wanted while the 发送 pane shows, as a menu with "发送到" opens, and as
  something is dragged off a station or from another program over one: Glance asks
  the sensors to turn `Switch::NearbySend` on (the helper's `nearby send on`, the firewall rule, its task run anew),
  and off again a minute after it was last wanted with no sending under way. A Glance that ended while it was on
  turns it off as it starts.

### Android

- **A whole LocalSend device.** While receiving (the app in front, or 后台接收 on) it serves LocalSend v2 over HTTPS on
  53317 (another where taken) with the `glance-nearby` key and its certificate, asking for a client certificate
  without requiring one, and announces itself by multicast (a `MulticastLock` held), answering others' announcements
  by `register`. It keeps the devices it hears for the send sheet.
- **Who it takes from.** A paired PC (its nearby fingerprint, from `/v1/nearby`, presented as its client certificate)
  without asking. A device trusted on this phone (verified only) without asking. Anyone else per "来自未信任设备的文件":
  每次询问 (default) or 一律拒绝. Asking is a notification, "<device> 请求发送", what and how large, with 拒绝, 接收 and
  始终接收 (始终接收 only where it presented its certificate), answered within 60 s or refused.
- **Where it goes.** Pictures to `Pictures/Glance`, videos to `Movies/Glance` (both in the gallery's "Glance"), other
  files and folders to `Download/Glance` (a folder's inner places kept), all through MediaStore. Words are no file: a
  notification shows them (three lines) with 复制, and they are kept in 最近收到.
- **Notifications.** Receiving: "正在接收「name」" (or n 项), from whom, a bar, 取消. Received: "已收到「name」", "来自 X ·
  已存入相册" or "· 已存入 下载/Glance", the picture where it is one, 打开. Words: "收到文字", 复制 ("已复制").
- **后台接收** (off): on, a foreground service (type connectedDevice) keeps receiving, with a quiet notification, and
  the system is asked not to optimise the app for the battery (the question auto-send asks). Off, the app receives
  only while it is open.
- **Settings.** "已配对的电脑" becomes **设备** (+ 添加电脑): paired PCs ("已配对 · 可控制该电脑、直接接收文件", 解除配对)
  and trusted devices ("已信任 · 直接接收文件", 移除). A section **附近传输**: 后台接收, 来自未信任设备的文件, 本机名称 (the
  device's name by default), 最近收到 (the last 20, pressed to open, words to copy).
- **Sending.** The send sheet lists paired PCs ("已配对的电脑") and then "附近的设备" found (looking while it is open),
  Glance's first, by name, as the PC lists them: each keeps its place as it says itself again every few seconds (they
  were listed the one heard last first, and moved under the finger). A device not paired is sent to as LocalSend sends: "等待对方接受", its PIN asked for on a 401, refused said so.
- **The pairing scanner** takes the new code (above).

### Order of work

1. This design (here).
2. PC: one name, the pairing code, per-phone switches in the helper, trusting a device found.
3. PC: the settings split (设备, 手机遥控, 附近传输 with 保存位置).
4. PC: the 发送 pane, Explorer's 发送到, sending while not receiving.
5. PC: the menu's submenus, "发送到" in the three lists, the strip at the panel's foot for any drag.
6. Android: the server, discovery, receiving, notifications, settings, the send sheet, the scanner.
7. Tests both ways, then a live test with the Fold and another PC (the 270KP).

## The remote's page and its addresses (2026-11-27)

A tester asked to connect a phone from another network: the phone needs the remote over IPv6, and an iPhone, which
has no app, needs files both ways on the page.

- **Every address in the code.** The pairing link carries this PC's other routed addresses after the key:
  `http://<host>:<port>/#k=<key>&n=<name>&a=<addr>,<addr>` (raw, three at most, so the code stays readable). The
  host is the IPv4 address, or the IPv6 one as chosen beside the iPhone's step (above). The helper's signed state
  answers carry `addresses` too, so the app keeps them current.
- **The phone channel over IPv6.** The remote's listener (port 47631) is dual-stack as the nearby one is, its peers
  read canonical. Its firewall rule allows TCP from any address (requests are signed with the key a phone paired by,
  so no one else is answered), opened while the remote or nearby transfer is on.
- **The app.** A PC keeps the addresses it was told (8 at most, the one it moved from among them). Not reached at its
  address, it is looked for on the local network as before, then asked at each other address at once (3 s), signed:
  only an address whose answer is signed by the key is taken (another machine there is passed over for the PC).
- **Sealed on the way.** The page is plain HTTP (a phone's browser trusts no certificate of the PC's making), so what
  it sends and fetches is enciphered: ChaCha20 (RFC 8439, counter from 0) under `HMAC-SHA256(pairing key, "glance
  transfer")`, each thing a random 12-byte nonce then its ciphertext (`seal` in the helper, `seal`/`unseal` on the
  page, written out: a page not served over HTTPS has no `crypto.subtle`). The request or answer carrying it is signed
  over the sealed bytes (encrypt-then-MAC). Sealed: offers, pieces both ways, and the page's `incoming` (hex). The
  pairing key reached the phone in the code's link after the `#`, never over the network.
- **A browser, signed.** The page signs one part more than the app does, `browser`, after the session: a request
  marked as a browser's on the way (which makes its phone a page's for good) is forged.
- **Files from the page.** `POST /v1/send/offer`, its body sealed `{id, files: [{name, size, type}]}` or `{id,
  words}` (`id` the page's own: the same offer sent again, its answer lost, is answered as it was, nothing asked or
  given twice, and sent again while the first is still asked about it waits for the first's answer. Kept for each
  offer and each receiving, so another tab of the same phone does not undo it): taken as the phone's files are (its 直接接收文件 switch), else asked about as any device's, never
  trusted by the answer (a page has no certificate: it is known as `web:<phone id>`). Words come whole. Files then come
  as `POST /v1/send/piece?s=<session>&f=<file>&at=<offset>`, the body a sealed piece (512 KB at most), signed over the
  SHA-256 of its body (`X-Glance-Body`): the head is checked before the body is waited for, and only then is it given
  60 s to arrive (unsigned, 5 s as any request, so no one unpaired holds the helper's room). A piece out of place is
  refused, an empty one too (but an empty file's), one sent again taken as come, the last too once the receiving
  ended (for 120 s). Into the inbox as any receiving's (marked as from the Internet, a receipt for Glance). `POST
  /v1/send/cancel {session}` gives it up, what came of a file going. `{session: "", offer}` takes back that offer,
  refused when it comes (it may come after), taken back from the user while they are asked about it. A LocalSend
  `/cancel` from the same address never touches a page's (two phones behind one router share it), nor a sending whose
  device presented its certificate unless it presents it again. Callers over IPv6 are counted by their /64 in both servers' 16-at-once limit.
- **Files to the page.** A paired phone's page asking `/v1/state` is open for 8 s: the helper lists it among the
  devices (`web:<id>`, kind mobile), so Glance lists it among the paired phones in every 发送到 while it is open. A
  sending to it waits (`Waiting`) and is told in the page's state (`incoming`, sealed: `{job, files: [{id, name, size,
  type, words: bool}]}`). The page fetches `POST /v1/take/piece {job, file, at}` (the answer a sealed piece, signed),
  words too (at once where the sending is words alone, else with its files once taken), `Sending` as it does. Once it
  has all it says `POST /v1/take/done {job}`: only then `Sent` (an answer lost on the way, the piece or the done is
  asked again and answered as it ended: a sending cancelled before the page says it has it is cancelled, 410).
  `POST /v1/take/refuse {job}` refuses it. Not fetched from for 120 s it fails.
  cancelled from Glance it is offered no more at once and told so.
- **The page.** Two cards outside what the 2 s poll redraws: 发送到电脑 (a box "输入要发送的文字", 选择照片或文件, 发送文字,
  progress "正在发送 N%" with 取消, then "已发送 N 个文件", "等待电脑确认" where the PC asks, and why not: 电脑已拒绝接收,
  电脑正在接收其他内容, 文件超出电脑可接收的大小, 电脑未开启附近传输), and 电脑发来 N 个文件 / 电脑发来的文字 (each file's name
  and size, 拒绝 | 接收, "正在接收 N%", then 保存 per file and a picture under it as wide as the card, "长按图片可存储到
  照片。" on an iPhone, words with 复制, 关闭), a card for each sending: one taken stays with its 保存 while the next
  comes. One the PC stops offering before it is taken says 电脑已停止发送 with 关闭. A poll answer older than one already
  taken is not taken. A sending ended or closed here stays the same sending, however late a poll answers, till a
  poll asked after that no longer lists it (a later one of the same number, Glance started again, is another). A
  taking that failed on the way may be taken again while the PC offers it. The remote off on the PC, the page says 手机遥控已关闭 and still sends and receives. Android's
  page offers the app for sharing from other apps and finding the PC as its address changes.

## Held for a phone (2026-11-29)

A tester's phone on a campus network reached the PC (the remote over IPv6, the pairing) but the PC could not reach it:
nearby sending to it failed. The phone channel already crosses that way, so what the PC cannot deliver it holds, and
the paired app takes it.

- **Not reached.** The helper sends directly as before. Not reached means the device was not found nearby, or its
  socket or TLS handshake failed with nothing of it said (a certificate that is not the one trusted counts too: that
  device is not the phone). The handshake is given 3 s as reaching it is (a device that takes the connection and says
  nothing is not reached that soon), the 120 s for its user to answer only after. A device that answered and refused,
  or broke off after taking something, fails as before.
- **Held.** Not reached, a sending to a device whose certificate is a paired app's (`run::app_of`: the trusted entry
  of that fingerprint, its phone paired by the app, not a page) is held for that phone (`Pages::hold`, the same offers
  a page's are, `State::Held`, "等待手机接收" / "Waiting for the phone" in Glance, with ×). Held 10 min untaken, 120 s
  once its taking began and stopped. A device not paired that way fails as before ("the device was not reached").
  A phone tells the certificate it receives by and cannot prove it: one that another phone still paired told is not
  taken from it (`run::trust_phone`), so no paired phone has another's sendings held for itself.
- **A sending's number is its own.** Glance numbers its sendings on from a number drawn at random below 2^52 as a run
  first sends (`nearby::first_job`), not from 1 again: the helper and a phone keep a sending by its number past
  Glance's end, so a restarted Glance's sending is never taken for one the phone had. An offer's listing is at most
  `LISTED_MOST` (1 MiB, about ten thousand files): a sending listed longer fails, as the app reads one answer of so
  much at most.
- **The firewall.** The phones' rule is open while the helper runs for anything, sending alone too (`phone::opened`):
  a PC that only sends must still let the phone ask for what it holds.
- **Asked for.** The app asks `GET /v1/take/held`, signed as any phone request: answered at once with a held sending
  (`incoming`, sealed as the page's: `{job, files: [{id, name, size, type, words}]}`), else after 25 s with null and
  asked again (a long poll: the helper waits on the offers' `Condvar`). Then it fetches and says done or refuse exactly
  as the page does (`/v1/take/piece`, `/v1/take/done`, `/v1/take/refuse`). Cancelled from Glance it is offered no more.
- **The app.** Asks each paired PC on a thread of its own while it receives (in front, or 后台接收 on), started with the
  receiving and again every minute (`Held.askAll`, for PCs paired since or that stopped answering). Not answered, it
  waits 30 s and looks for the PC (`Nearby.reach`) before asking again. Answered "no such thing" (an older Glance) or
  refused, it stops asking that PC. What it is given is received as a trusted sending of that PC's is (the paired PC
  is trusted): words alone shown as words, files into a receiving with its notification and cancel, turned down where
  they cannot be kept (no leave, no room). ChaCha20 is written out in `Seal.kt` (minSdk 26 has none built in), tested
  with RFC 8439's vector.
- **A taking, by its sending's number** (`Held.Taking`, kept while the app runs, not by the asking thread, kept while
  it is taken and 10 min after it was last offered): what came whole is not fetched again when it is asked for anew
  (broken off, or receiving turned off and on), and one cancelled here is turned down as often as it is offered till
  the PC hears it. All here, the PC is told so while the receiving is still kept up and not idle (asked again for as
  long as the PC waits, 120 s, unless it is cancelled meanwhile: then turned down), and the receiving ends, once,
  whichever ends it (a cancel, its idling, or the taking). A file is listed as come, or the receiving cancelled, at
  once under its lock: a cancelled receiving never lists a file after it ended.
- **The names.** A paired phone not found is listed by the name it last said nearby (its trusted alias), not the one
  it was paired by (the app pairs by its model), so it keeps one name found or not.

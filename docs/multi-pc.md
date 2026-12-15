# Viewing another PC (multi-PC view)

Agreed with the owner on 2026-11-28 from the approved mockup (v3, artifact 9KEBNjEZkaiN37Tvvv1436). One screen shows
all of the owner's PCs: the panel switches to another PC's readings, search covers every paired PC, and the disk
organizer looks at another PC's drives. It is built in three steps, each released only with the others in 0.5:

1. **Pairing and panel switching** (this note in full).
2. Search across PCs (the scope dropdown, remote rows, fetching a result into the station).
3. The disk organizer on another PC, read-only.

Everything another PC may do here is reading. Nothing changes on a PC because another PC looked at it.

## Terms

The owner asked for as few terms as possible.

- **配对 / Pair** is for every Glance device, phones and PCs alike. Both sides confirm. A phone scans a QR code, and a
  PC compares six digits. A paired PC may view this PC (a switch, on by default) and its files are taken without
  asking (a switch, on by default).
- **信任 / Trust** stays for LocalSend devices alone. It means only that their files are taken without asking.

## What it does (step 1)

### The devices page (Settings, 设备)

The existing page is kept. Its groups, in order:

1. **已配对的设备 / Paired devices** (was 已配对的手机). Phones first, as now, then PCs in the order they were paired.
   A PC's row opens like a phone's. Opened, it shows:
   - the switch 可以查看本机 / Can view this PC, on by default;
   - the switch 直接接收文件 / Accept files automatically, on by default;
   - one line: when it was paired, when it last viewed this PC, and the address it was last reached at;
   - 移除 / Remove.
2. **已信任的设备 / Trusted devices**, as now (LocalSend devices, and Glance devices trusted before pairing existed).
3. **附近发现的设备 / Devices nearby**, as now. A Glance PC that can pair (see `pair` in `Info`) has 配对 / Pair in
   place of 信任 / Trust. A Glance PC already trusted gets 配对 too, and once paired it moves from the trusted group
   to the paired one (its trust goes: being paired includes it).

Pressing 配对 opens a small dialog over the page: "与 X 配对 / Pair with X", the six digits large, the line
"确认下面的数字与那台电脑上显示的相同。/ Make sure X shows the same digits.", and 配对 / Pair and 取消 / Cancel.
Before the digits come it shows "正在连接 / Connecting" with Pair greyed out.

The other PC shows a notice at its screen's edge, as nearby transfer asks: "Y 请求配对 / Y wants to pair", the same
six digits, and 拒绝 / Decline and 允许 / Allow. It goes after 60 s unanswered.

Both must confirm. The PC that asked confirms with 配对, the other with 允许, in either order. When both have, each
lists the other under 已配对的设备. When the other declines, the dialog says "X 拒绝了配对 / X declined" and keeps
only 关闭 / Close. When it times out or the other PC is not reached, "未能配对 / Couldn't pair" and 关闭.

Removing a paired PC on either side removes the pairing on both (see `forget`).

### The panel's bar

With no PC paired the bar is as it is now. With one or more:

- The uptime stays at the left and the buttons at the right. In the middle are one dot per PC (this PC first, the
  others in the order they were paired) and the name of the PC shown, with a chevron. The dot of the PC shown is
  drawn long. A PC not reached is a hollow dot. A narrow panel folds the uptime away first.
- Switching: the mouse wheel over the bar, a horizontal swipe of the touchpad over the panel, or a click on a dot.
  PCs not reached are skipped by the wheel and the swipe (a click on a hollow dot still tries it).
- The whole page slides sideways to the next PC (the bar stays, its long dot moving to the PC shown; the panel takes
  its new size at once, as it does when its columns change). A PC whose readings came before is
  drawn with them, dimmed, till new ones come. A PC not viewed yet this session shows "正在连接 X / Connecting to X"
  in a page as high as this PC's, till its first readings come.
- No answer within 3 s: the page says "无法连接 X / Can't reach X" with 重试 / Retry and 查看本机 / View this PC. The
  same page, with the reason, where X answers but cannot be viewed: "X 不允许本机查看 / X doesn't allow this PC to
  view it", or "X 上的 Glance 未运行 / Glance isn't running on X".
- Readings stop coming while shown (none within three of its intervals, and 5 s at least): they stay, dimmed, and a
  red dot sits by the name. Its hover card says "与 X 的连接已断开，正在重试 / Lost connection to X. Retrying."
- A PC unpaired while it is shown: the panel slides back to this PC.
- A click on the name opens a list: each PC with its CPU and GPU load (from `hello`), a mark on the one shown, then
  管理设备 / Manage devices (the devices page).
- While another PC is shown, the game mode and overlay buttons are hidden, and nothing in the panel acts on either PC
  (see *Read-only while remote*), but its media and volume controls (see *Step 4*).
- The panel always opens on this PC. Each panel (one to an edge or a screen) shows a PC of its own.

Only the monitor part switches. The workbench, music, AI and the other parts stay this PC's.

## Pairing protocol

Both PCs run the helper's nearby transfer (it runs while receiving or sending is on, while any PC is paired or
still to be told it was removed, and while the devices page shows, as it does while the nearby page shows: so two PCs
with nothing else on pair with the devices page open on both). B is known to A as a device found nearby or added by its address, with B's
certificate fingerprint as B announced it (over HTTPS, every connection to B is pinned to it).

Each helper says it can pair in what it says of itself (`Info.pair: 1`, the protocol's version, beside `glance`).
Older Glance PCs say nothing and are trusted, not paired.

The order is Bluetooth's numeric comparison: the PC asked commits to its nonce first.

1. **begin.** A, presenting its own certificate, asks B `POST /api/glance/v1/pair/begin` with `{"alias": A's
   name, "port": A's nearby port, "addresses": [where else A is reached], "machine": A's machine}` (see below). B requires a certificate presented and
   the port (else 400), and knows A by the certificate from then on (A's fingerprint is the one it presented, never
   one it says). Allowed, B keeps A reached where it found A nearby, then where A asked from at that port, then the
   addresses A told: B need never have found A nearby (no multicast across a NAT or between networks). B holds one pairing at a time (another is answered 409 `busy`) and gives it up
   90 s after begin. B draws nB, 32 random bytes, and answers `{"id": random, "commit": hex(SHA-256(nB)), "alias":
   B's name, "machine": B's machine}`.
2. **reveal.** A draws nA, 32 random bytes, and asks `POST /pair/reveal` with `{"id", "nonce": hex(nA)}`. B answers
   `{"nonce": hex(nB)}`, computes the code, and tells its Glance `pair_asked` (the notice shows). A checks SHA-256(nB)
   is the commit (else it gives up, telling B `cancel`) and computes the code. The code is
   `SHA-256("glance-pair-1" ‖ fpA ‖ fpB ‖ nA ‖ nB)`, its first 8 bytes as a big-endian number mod 1 000 000, six
   digits with leading zeros, where fpA is the asker's fingerprint and fpB the asked one's, each as 64 capital hex
   digits, and nA, nB the bytes themselves.
3. **confirm.** A's user presses 配对: A asks `POST /pair/confirm` with `{"id"}`. B answers once its user has
   (allowed, declined, or 60 s after the notice showed): `{"allowed": bool}`. B's user may answer first: B holds the
   answer till A's confirm comes, or the pairing is given up. Allowed, B keeps A as paired and answers, and A keeps B
   as the answer comes.
4. **cancel.** A's user presses 取消, or closes the dialog: `POST /pair/cancel` with `{"id"}`, and B takes its notice
   back. A cancel after B allowed and answered (the two crossed) is followed by `forget` (below).

Each step after begin must present the certificate begin presented, for the pairing it names, in this order: a
reveal once, a confirm only after the reveal, none after a cancel, a decline or the end of the 90 s. Anything else is
answered 403, and the pairing is given up. A and B may each ask the other at once: they are two pairings, and both
ending allowed pairs them once.

Why the asked PC commits first: A pins B's fingerprint from an announcement anyone on the network can make, so
someone in between could answer as B with a certificate of their own and pass A on to B with theirs. The digits are
computed from the two fingerprints each side actually sees, so in that case A's and B's are computed over different
fingerprints, and the one in between would have to make them agree anyway. It cannot choose a nonce to: toward A it
commits before it sees nA, and toward B it gives its nonce before B reveals nB. B shows its notice as it reveals, so
every try that could agree shows on B, and one in a million does by chance.

### What is kept

The helper's configuration keeps, in `nearby.paired`, a list of:

```json
{ "fingerprint": "AB12…", "alias": "WORKSTATION", "view_me": true, "files": true,
  "since": 1764331200, "viewed": 1764332160, "addresses": ["10.0.0.144:53320", "[2001:da8::1c]:53320"] }
```

- `view_me`: it may view this PC. Off, every `/api/glance/v1` request of its is answered 403 `not allowed`.
- `files`: what it sends is taken without asking (as a trusted device's, see `Kept::trusts`), while receiving is on.
- `viewed`: when it last viewed this PC (seconds), written at most once a minute.
- `addresses`: where it was last reached, the one that last answered first (as a device added by its address).
- `machine`: the PC as it stays across Glance installed anew on it, as it told it pairing or in its hellos (none for
  a PC that never told it): 32 capital hex digits, the first 16 bytes of SHA-256("glance-machine-1" ‖ Windows'
  MachineGuid in lowercase). Windows' number for its installation is never told as it is, and the machine is never
  announced, only told to a PC pairing and to those paired.
- `was`: the certificates the same PC was paired by before (Glance installed anew there makes a certificate anew),
  the latest last.

A PC that pairs again telling the machine of one paired already, by another certificate, takes that pairing's place
(on both sides, each keeping the other as it is told): its switches and when it last viewed are kept, its old
certificate goes into `was`, and nothing is told `forget` (no PC holds that certificate any longer). Glance shows the
PC paired now wherever it showed one of those it `was` (a panel, a widget, the disk organizer). Without this, a PC
reinstalled and paired again was listed twice under the same name, the stale one never reached again.

Beside it, `nearby.unpaired` keeps the PCs removed here that are still to be told (fingerprint, addresses, when),
see `forget`.

Glance reads the list where the helper keeps it (as it reads the trusted devices) and changes it through the helper:
`glance-remote nearby paired FINGERPRINT view on|off`, `... files on|off`. Removing goes through the running helper
(`forget`, below), since the other PC is told.

### forget

`Command::Unpair { fingerprint }`: the helper removes the PC, keeps it among those still to be told (`unpaired`, with
its addresses), and tells it `POST /pair/forget` (presenting its certificate, pinned to the other's). Not reached, it
is told again with each hello (below) till it is, or till it was removed 30 days ago. A helper told so by a paired
PC removes it.

A request from a certificate not paired is answered 403 `not paired`. A PC answered so by a PC paired with it, over a
connection pinned to that PC, removes it too, unless they paired in the last 90 s (the other may not have kept the
pairing yet, see confirm). That also ends a pairing kept on one side alone (B kept A, and A never had B's answer):
B's next hello after 90 s is answered `not paired`. (`not allowed` removes nothing.)

## The channel

Every route is under `/api/glance/v1` on the nearby HTTPS listener (ports 53320–53329, both IPv4 and IPv6, the
firewall rule nearby transfer already has). No new port. The routes are served while receiving files is off too (no
files are taken then).

| Route | Who may ask | Answer |
| --- | --- | --- |
| `POST /pair/begin` | any certificate presented | see the pairing protocol |
| `POST /pair/reveal`, `/pair/confirm`, `/pair/cancel` | the certificate the pairing began with | see the pairing protocol |
| `POST /pair/forget` | a paired PC | removes the asker |
| `GET /hello` | a paired PC | `{"alias", "pair": 1, "view": bool, "addresses": [...], "loads": {"cpu", "gpu"}, "machine"}`: `machine` this PC as it stays across Glance installed anew (see what is kept), `view` says whether the asker may view this PC, `loads` (only where it may) the latest CPU and GPU load (%) Glance left for phones (`reads::read`), `addresses` where this PC is reached. |
| `GET /panel` | a paired PC it lets view it | `{"generation", "revision", "next", "now", "info": StaticInfo, "interval_ms", "samples": [Sample]}`: the hardware, the sampling interval, the samples of the longest chart span (300 s), oldest first, the mirror's generation, the cursor to ask `next` from, and this PC's clock (ms since 1970). |
| `GET /panel/next?generation=G&from=N` | a paired PC it lets view it | `{"next", "now", "revision", "samples": [Sample]}`: the samples from cursor `N` on (`next` of the last answer), waited for up to 2 s (none came: an empty list). Another generation than `G`, or none: 409 `start again` (the viewer asks `panel`). |

Every other request, and a request from a certificate not paired, is 403 (`not paired`). A reading route of a PC
paired that this PC does not let view it is 403 `not allowed`, asked again as a `next` that waited is answered (a
switch turned off while it waited). Glance not running on this PC: 503 `not running`. An answer is 32 MB at most.

A paired PC is said hello every 60 s by each helper (at the address that last answered first, then its others),
which tells whether it is reached (the dot), its loads (the PC list) and its addresses (kept, as for a device added by
its address). Its name is kept as it says it. The PCs still to be told they were removed are told then too.

### Readings on the PC viewed

The readings come from Glance, over the nearby link pipes the helper already has (no new pipe, and not the agent
interface's), only while someone views:

- The first `panel` request (no one viewing before) makes the helper tell Glance `watched { on: true }`, and start
  a new generation of its mirror. Glance, holding what it sends samples under (so that no sample is sent between),
  answers `machine { info, interval_ms }`, its history as `samples { samples }` lines (each under 4 MB), and
  `history_done`, then a `samples` line with each new sample while it is watched. The helper numbers the samples as
  they come (the cursor), keeps the last 300 s of them by their time, takes none older than the last it has (a
  sample both in the history and sent new), and answers `panel` once the history is done (waited for up to 2 s, else
  503 `not running`). The interval or the hardware changed: Glance sends `machine` again, which counts its `revision` on (a viewer
  told another revision by `next` asks `panel` again).
- While watched, Glance reads what it reads only while its panel shows (the busiest programs, the network adapter)
  every sample, as if its own panel were open (`refresh_slow`): the viewer sees what the panel would show.
- No request for 15 s, or Glance gone from the pipes: `watched { on: false }` (where Glance is there), and the
  mirror is let go of (its generation ends). The helper's link come again with someone still viewing: watched again,
  a new generation.

A sample is `Sample` as Glance serializes it (serde), not the agent interface's readings. Each is a few KB: the first
`panel` of a 1 s interval is about a megabyte, of 250 ms about four, and each `next` a sample or a few.

### Readings on the PC viewing

- Glance tells its helper `view { pcs }`, the PCs its panels show (none: an empty list), as that changes. The panel
  closed, or this PC shown again, it is left out. The helper linked again (it, or Glance, restarted), Glance tells
  it again.
- For each, the helper asks `panel`, then `panel/next` again and again from the cursor, pinned to its fingerprint and
  presenting its own certificate, at the address it was last reached at (then the others it is known at, then where
  it is found nearby). It tells Glance `machine { pc, info, interval_ms }`, then `samples { pc, samples }` (each
  line under 4 MB), and `viewing { pc, state }` as reaching it goes: `reaching`, `reached`, `lost` (a request failed
  after it was reached: tried again every 2 s), `refused { why }` (403 `not allowed`, or `not paired`: removed then),
  `not_running` (503). Each sample's time is moved by how far the PC's clock is from this one's (`now` against this
  PC's clock as the answer came), so its charts line up with this PC's.
- Glance keeps a machine for each PC it was told of: its hardware, its samples (the longest chart span), what it has
  shown (`Seen`, from its samples alone), its interval, how reaching it goes and when its last sample came. Nothing
  of this PC's is touched by it: not the game played, not the overlay, not what AI tools are given of the readings.
  The panel draws from the machine of the PC it shows in place of this PC's own (`Controller::info`, `history`,
  `seen`), and its charts by that PC's interval. A machine's samples are kept while Glance runs (the panel switches
  back to a PC at once, its readings old, dimmed till new ones come), and let go of when the PC is unpaired.
- Hellos are told as `hello { pc, reached, view, loads }` (the dots, the PC list).

### Read-only while remote

While another PC is shown, the panel draws that PC's readings and does nothing on either PC:

- The game mode and overlay buttons are hidden.
- What a lane does when pressed (ending a program, the microphone's mute, a drive opened in File Explorer, the
  devices' and WSL's and Docker's actions) does nothing, and is drawn without its hover. What only this PC can say
  (the AI tools, the station) is not drawn in the remote page: those lanes are left out.
- Since step 4, the time module is drawn of the PC shown, and its media and volume controls act on that PC where it
  lets this one control them (see *Step 4*).

## Copy

Chinese written directly (see the glance-writer skill), English as Windows' settings write.

| Where | 中文 | English |
| --- | --- | --- |
| Devices group | 已配对的设备 | Paired devices |
| Nearby row button | 配对 | Pair |
| PC row switch | 可以查看本机 | Can view this PC |
| PC row switch | 直接接收文件 | Accept files automatically |
| PC row line | 今天 20:15 配对 · 今天 20:31 查看过本机 · 10.0.0.144 | Paired today 20:15 · Viewed this PC today 20:31 · 10.0.0.144 |
| PC row line, never viewed | 今天 20:15 配对 · 10.0.0.144 | Paired today 20:15 · 10.0.0.144 |
| Dialog title | 与 X 配对 | Pair with X |
| Dialog line | 确认下面的数字与 X 上显示的相同 | Make sure X shows the same digits |
| Dialog buttons | 取消 · 配对（确认后只有取消，结束后为关闭） | Cancel · Pair (Cancel alone once confirmed, Close once over) |
| Dialog, waiting | 正在连接 | Connecting |
| Dialog, after confirm | 等待 X 允许 | Waiting for X to allow |
| Dialog, declined | X 拒绝了配对 | X declined |
| Dialog, failed | 未能配对 | Couldn't pair |
| Notice | Y 请求配对 | Y wants to pair |
| Notice buttons | 拒绝 · 允许 | Decline · Allow |
| Panel, unreachable | 无法连接 X | Can't reach X |
| Panel buttons | 重试 · 查看本机 | Retry · View this PC |
| Lost hover card | 与 X 的连接已断开，正在重试 | Lost connection to X. Retrying. |
| Panel, refused | X 不允许本机查看 | X doesn't allow this PC to view it |
| Panel, not running | X 上的 Glance 未运行 | Glance isn't running on X |
| Panel, first time | 正在连接 X | Connecting to X |
| Dialog, busy | X 正在与其他设备配对 | X is pairing with another device |
| PC list | 管理设备 | Manage devices |
| PC list, a PC's load | CPU 12% · GPU 30% | CPU 12% · GPU 30% |
| PC list, not reached | 未连接 | Not connected |
| A dot's hover card | the PC's name | the PC's name |

## Tests

- The code: the same on both sides from the same nonces and fingerprints, different for a fingerprint changed, six
  digits with leading zeros; a reveal that does not match its commit gives the pairing up.
- The pairing over two receivers in one test (as `nearby::tests` runs two): begin, reveal, confirm and allow in
  both orders, decline, cancel, a second pairing while one goes (409), expiry, no certificate presented (403).
- The routes: a certificate not paired is 403 `not paired`, `view_me` off is 403 `not allowed`, `panel` waits for
  Glance's history, `panel/next` waits and answers what came after `T`, watched ends after 15 s.
- The viewer: `lost` after a request fails, `reached` again as one is answered, `refused` and the PC removed on
  `not paired`.
- Glance: the machine for a PC takes `machine` and `samples` (the history capped, its `Seen`), the bar's dots and
  wheel order skip PCs not reached, a page drawn remote hides the game and overlay buttons and the local-only lanes,
  and no press acts while remote.
- Live, on this PC and the 270K Plus: pair both ways, view each other, unplug the network, remove on one side.

# Step 2: search across PCs

Agreed in the same mockup (v3): search covers every paired PC by default, this PC's results first and as they are
now, each other PC's in a group of its own after them. A file of another PC is fetched into the station (a copy) and
opened there. Nothing on the PC searched changes. Reviewed by Codex on 2026-11-29 before it was built (its fourteen
points are taken in below).

## What it does

### The scope

- The chips' row ends, at its right, in a scope button: 所有电脑 (the default), 本机, then each paired PC in the
  order they were paired. A PC not reached at its last hello is dimmed in the list, and can still be chosen (it is
  asked, and said not answered if it does not). The button is there only while a PC is paired.
- The scope goes back to 所有电脑 each time the window is shown, as the chips go back to 全部.
- 所有电脑: this PC's results are found and drawn as now, first. Each other PC that answers adds a group after them
  (and after one another, in the order they answer): a heading with the PC's name and how many it found, its best
  three, and 显示全部 where it found more, which shows up to 40 of that PC (as 显示全部 shows this PC's files).
- One PC (本机 or another): only its results, as a view of one kind lists them now (up to 60, best first, how many
  more at the end), with no heading. 本机 is today's search exactly.
- Another PC's results are only files and folders: the views 应用和设置 and Glance find nothing there. With another
  PC chosen alone, those two chips are dimmed and cannot be chosen (one chosen before switches to 全部). Nothing
  typed, another PC chosen alone shows one line, 输入名称以搜索 X 上的文件.
- Each PC searched is waited for 1.5 s at most. One that answers late is not added any more (what is shown does not
  move under the user). One not reached, not answering in time, refusing, or without Glance running is named in the
  foot: 未能搜索 X、Y. A PC asked alone and not answering shows that line in place of results.
- What comes later never moves what the user is on: the row picked, the row a quick look shows, and an action asked
  before what was typed was found (Enter pressed early) are all kept by what the row is (its PC and path), never by
  its place among the rows. So is the row a menu was opened on: chosen once rows moved, the menu acts on that row, or
  on none where it is gone. A row the user picked (a click, a key, the look moved) stays picked as this PC's own found
  comes, and its look stays. The look's arrows go through the rows as they are now. Enter pressed before there is a
  row to act on (a PC searched alone that has not answered) is done once it answers, or once it is said not to.

### Another PC's rows

- A row of another PC's is its own kind of row (`What::Remote { pc, path }`), never a path of this PC's: nothing that
  acts on this PC's files (open, show in File Explorer, run as administrator, drag out, the local size and time
  read after) ever takes one.
- Drawn as this PC's are (the icon of its kind, the name with what matched marked, its folder under it), with the
  size and the time it changed as that PC's index has them. A folder's size is all it holds, where that PC could sum
  it in time (else none is shown).
- Picked or under the pointer, the row shows a fetch button at its right (Lucide `download`). Its hover card: 取回到中转站,
  for a folder with its size where it is known (取回到中转站 · 1.2 GB). Pressed, a file is fetched into the station, not
  asked (the user pressed it). A folder is listed first, and over 1 GB in all asks in the foot (取回 1.2 GB？ with 取回 and
  取消). While it comes the button is a ring of how much has come (pressed again: the fetch stopped, nothing of it
  kept, hover card 停止取回), then a check for 3 s (Lucide `check`, hover card 已取回到中转站: pressed then, nothing
  is done) and the foot says 已取回到中转站. The card under the pointer changes with it.
- Enter or a double click: fetched, then opened from the station. Over 200 MB (a file), or 1 GB (a folder), as its
  listing says, it asks first in the foot: 取回 1.2 GB 后打开？ with 取回 and 取消. A folder is opened as the station
  opens a group. It is opened only once the station holds all of it.
- Its menu: 取回并打开, 快速查看, 取回到中转站, 复制路径. No 在文件资源管理器中显示, no 以管理员身份运行, no 在磁盘整理中
  查看 (step 3 adds that one for folders).
- Ctrl+Q (quick look) shows at once its name, size, PC and path, then the preview that PC makes (a picture, a page's
  first page, a video's frame, a text file's first words) as it comes. The look's buttons are 取回 and 取回并打开.
  No preview comes (none made, not in 5 s, or the file is only in the cloud there): the kind's icon stays.
- A fetch that fails keeps nothing of it, and says why in the foot: 未能取回：X 未响应, 文件已不存在, 无法读取此文件,
  文件仅存储在云端, 文件在取回时发生了更改, 磁盘空间不足, 文件太多 (a folder with no file in it that could be read:
  文件夹中没有可读取的文件). A folder fetched with some of its files not read (not to be read by that user, or only in
  the cloud) says so: 已取回到中转站，3 个文件未能读取.

### The devices page

- A PC's switch 可以查看本机 now also lets it fetch this PC's files: its line says 它可以查看本机的监控读数、搜索和取回
  文件、查看磁盘，不能更改.

## What a paired PC may read

A paired PC let view this one reads what this PC's signed-in user may read, less the places where Windows and
programs keep their own (secrets among them: this helper's own key, the phones' pairing keys, browsers' sign-ins,
SSH keys). Not served, nor found by search:

- the Windows folder (`%SystemRoot%`), `%ProgramData%`, each drive's `$Recycle.Bin` and `System Volume Information`;
- the user's `AppData` (Roaming, Local and LocalLow each where it is, one moved elsewhere too, and the profile's own
  `AppData` folder, where Glance's own state is too), and each folder or file whose
  name starts with a dot directly in the user's profile folder (`.ssh`, `.aws`, `.config`, `.gnupg` and their kind).

These are checked against where a path really leads (`GetFinalPathNameByHandleW` of the file or folder opened), not
only as it is written. A cloud file (OneDrive's and its kind's) is a file as any other: its reparse point
(`IO_REPARSE_TAG_CLOUD` and its kinds) is not taken for a link, as a junction's or a symbolic link's is. A file only
in the cloud (recalled as it is read, or offline) is not read for another PC: it
would be downloaded onto this PC, which changes it.

Glance elevated (run as administrator) answers no other PC's search or look: its index and its previews may hold what
the user may not read. Its helper answers those 403 `elevated`. Fetching is the helper's own and goes on (it reads as
the signed-in user, unelevated: see below).

With its file index turned off (General, File index), Glance answers no other PC's search or look at a drive either:
nothing of its drives is listed or kept current then. Its helper answers those 503 `index off`, which the asking PC
tells as `index_off` (「X 的文件索引已关闭」 / "File index is off on X").

## The channel (step 2)

Four routes more under `/api/glance/v1`, each for a paired PC it lets view it (403 `not paired` or `not allowed` as
the others are). Each checks again, before it answers, that the PC is still paired and let view (a switch turned off
or a removal while it worked is refused). `viewed` is noted as `panel` notes it.

| Route | Answer |
| --- | --- |
| `POST /search` `{"typed", "only", "kinds", "order", "most"}` | `{"hits": [{"path", "name", "folder", "marks", "rank", "size", "written"}], "total", "folders"}`: what this PC's search finds for it (`typed` some and at most 1000 characters, `only`: `files`, `folders` or none, `kinds` the extensions a view allows (64 at most) or none, `order` as `search::Order`, `most` 1 to 60 hits in all). `size` of a folder is what it holds where it was summed in time, else none, and `written` is ms since 1970. Hits in the places not served are left out before they are counted and the best taken (Glance's search leaves those places out, and the helper checks each hit again). 503 `late`: not found in 1.2 s. 503 `not running`: no Glance. 503 `index off`: its file index is off. |
| `POST /look` `{"path", "side"}` | `{"name", "size", "written", "folder", "picture", "words", "cut"}`: what quick look shows of it, made here. `picture` a JPEG (base64) of at most `side` (1 to 1600) px a side and 2 MB (made smaller till it fits): a picture's, a page's first page, a video's frame (the thumbnail Windows makes, as the station's), else none. `words` the first 64 KB of a text file (as quick look reads one), `cut` whether there was more. A file only in the cloud: its name, size and time alone (the helper answers it, Glance is not asked). 503 `late` after 5 s. |
| `POST /fetch/list` `{"path"}` | `{"root", "files": [{"name", "size", "written"}], "total", "skipped"}`: what fetching it takes. `root` is the name of what is fetched. A file: itself (its name). A folder: every file in it at any depth this user can open to read, by its place from the folder's own name (`trip/day 2/a.jpg`, as nearby transfer names them), no link or junction followed, none of the places not served, none only in the cloud (those counted in `skipped`, as the files that could not be opened are), each file's `written` said, 10 000 files at most (more: 413 `too many files`). Empty folders are not listed. A drive's root is not fetched (400). |
| `GET /fetch/file?path=P` | The file's bytes, `Content-Length` and `Glance-Written` (ms since 1970) said in the head. 404 `not there`, 403 `cannot be read`, 403 `in the cloud`. The pairing and the switch are checked again every 4 MB sent: turned off, the answer stops short. |

- A path asked of `look` or `fetch` must be absolute and plain (a drive letter, then names: no `\\?\` or `\\.\`, no
  share, no `.` or `..`, no stream), on a drive of this PC's that lies on a disk (fixed or removable), else 400 `not
  understood`. Then the file or folder is opened, and where it really is (the opened handle's final path) is checked
  the same way and against the places not served (else 403 `cannot be read`). A file is read from that same handle
  (no second open by name), and must be a file on a disk (`FILE_TYPE_DISK`, no device).
- `search` and `look` are answered by Glance (the index and the thumbnails are its), asked by the helper over the
  link: `{"kind": "question", "id", "question": {"search": {...}}, "until_ms"}` (or `look`), answered by a
  `reply { id, reply }` command. `until_ms` is when the helper stops waiting (1.2 s, 5 s on), in ms since 1970 by the
  PC's clock, which both share: Glance reading the question late does nothing for it after then. The helper answers
  503 `late` with no reply, 503 `not running` with no Glance linked. The helper filters a search's hits through the
  places not served before it answers, and a search leaves out the drives on no disk of the PC's (a network drive
  searched as its user asked) before it counts.
- A request to a paired PC (each `/hello`, `/panel`, a search, a look) is over by a time of its own however little its
  answer comes at a time: each read and write on it begins by then (a panel's answer 60 s, the others their own), and
  an answer's trailer (chunked) is no longer than a head may be.
- `fetch/list` and `fetch/file` are the helper's own: it runs as the signed-in user, unelevated, so it reads what that
  user may read and nothing more. Glance is not asked.

### Bounded work on the PC searched

- Glance answers one search at a time, on a thread of its own: a search asked while one is worked on waits, and one
  asked while another waits replaces it (the one replaced is replied `busy`, 503 `late`). A search is not stopped
  midway (search finds by drive, and a drive's finding is not cut short): one found after its 1.2 s is let go of.
- Looks are made one at a time on a thread of their own, the latest asked waiting (an older one waiting is replied
  none). A thumbnail Windows takes long to make holds the looks only, nothing else.
- The helper serves at most 16 connections of one address at once (as now), and lists at most one folder for each
  paired PC at once (another asked meanwhile: 409 `busy`).

### On the PC searching

- Glance tells its helper `search { job, pcs, search: { typed, only, kinds, order, most } }` as what is typed, the
  view, the order or the scope change (`pcs` the PCs the scope asks: none where it is this PC alone; `search` as
  `/search` takes it, the view's kinds as this PC's view reads them). `most` is 40 for all PCs (three shown, all 40
  at 显示全部 with nothing asked again) and 60 for one PC alone. A newer `search` replaces the older: what is found
  for an older job is not told. 显示全部 of this PC's asks nothing of the others.
- The helper keeps one search going to each PC at a time: one asked while another is on its way waits, the newest
  only, and goes when that one ends. Each has 1.5 s from when Glance asked it, for everything it takes (each address
  tried, the connection, TLS, the answer read): each socket's timeout is the time left. It tells
  `found { job, pc, hits, total, folders }` as each answers, or `unsearched { job, pc, why }` (`not_reached`, `late`,
  `refused`, `not_running`, `elevated`, `index_off`).
- `look { job, pc, path, side }` is told back as `looked { job, pc, look }` (`look` none where it could not be had),
  the picture checked to begin as a JPEG does and to be 2 MB at most, the line under the link's 8 MB (a look that is
  no JSON object is none). The PC looked at makes the look of where the path really leads (the helper's opened
  handle), never of the path as written. Glance takes the picture only where it begins as a JPEG does, and decodes it
  only where it is one of at most the side asked (read from its head before any pixel is made). Quick look waits for
  it only while it still shows that file (6.5 s at most), and asks for a paired PC's file only as it shows it (none
  read ahead beside it): one left before its look came is asked for again as it is shown again.
- `fetch { job, pc, path }`: the helper asks `fetch/list` and tells `listed { job, total, skipped, files }`. Glance
  tells `fetch_go { job }` (at once, or after the user agreed in the foot) or `stop_fetch { job }`. Then each file is
  asked by `fetch/file` at the path made of the fetched path's folder and its listed name (`/` taken as `\`, each name
  checked to begin with the root's name, the root one plain name, and to hold no empty part, `.`, `..` or `:`), and
  written into the inbox as a receiving's files are (`.part`, the head's length and written time checked against the
  listing, a head without its time as one not as old: else `changed`).
  It tells `fetching { job, done, of }` at most every 100 ms.
- A fetch is all or nothing. Whole, its files are named and its receipt written (the commit: a receipt not written
  fails it), and it tells `fetched { job, session }`. The commit is decided under the lock a stop takes: a stop
  before it keeps nothing, one after it finds the fetch kept. Failed or stopped before that, every file of it is
  removed and
  it tells `unfetched { job, why }` (`not_reached`, `not_there`, `cannot_be_read`, `in_the_cloud`, `changed`,
  `no_room`, `too_many`, `refused`, `stopped`). Several fetches may go at once (each its own job), and while a
  receiving goes.
- Room: before its files are asked, a fetch reserves its listed total. Fetches and receivings share one reservation
  on the inbox's drive: what all of them reserved, plus 1 GB, must stay free (else `no_room`). A file is 4 GB at
  most, and the station's limits (`most_file`, `most_sending`) apply as to a sending. A fetch's reservation is let go
  of as it ends, however it ends. A file that fails on its way (to be asked again at the next address, or sent
  again) takes its room again before what came of it is removed, so no other reservation finds that room free twice
  (a receiving's files alike).
- The helper started again removes from the inbox every `.part` and every file no receipt names (a fetch or a
  receiving cut off before its receipt was written: this closes the same gap receiving had), only where every
  receipt could be read (one held open meanwhile may name what would be taken for no one's: nothing is removed then).
- A fetch's receipt says it is one (`fetched: { job, pc }`). Glance takes it into the station whatever folder nearby
  files go to (the user asked for it here), as an item of its own (not joined with what came from that PC before),
  and tells the search window which item that is (`job` → item). The window opens it (Enter) only then. A receipt
  taken while the window is not there, or for a job it no longer knows (Glance restarted), is only kept, never opened,
  and so is one of a fetch stopped meanwhile, or of a PC other than the one asked. Jobs are numbered as nearby's
  sendings are (from a random start each run), so a receipt a run before left is never taken for a fetch of this one.
  Nothing taken in (every file of a folder skipped there) fails the fetch so. An item fetched stays alone: nothing
  that comes later from that PC joins it.
- The link gone (the helper or Glance ended) while searching, looking or fetching: every PC still searched is said
  not answered, the look shows the kind's icon, and each fetch going is shown failed (its files removed by the helper
  when it starts again).

## Copy (step 2)

| Where | 中文 | English |
| --- | --- | --- |
| Scope button, list | 所有电脑 · 本机 · X | All PCs · This PC · X |
| A PC's heading | X · 12 项 | X · 12 items |
| Nothing typed, one other PC | 输入名称以搜索 X 上的文件 | Type a name to search files on X |
| Foot, not answered | 未能搜索 X、Y | Couldn't search X, Y |
| Fetch button card | 取回到中转站 | Fetch to Station |
| Fetch button card, folder | 取回到中转站 · 1.2 GB | Fetch to Station · 1.2 GB |
| Fetch button card, coming | 停止取回 | Stop fetching |
| Foot, fetched (and the check's hover card) | 已取回到中转站 | Fetched to Station |
| Foot, fetched with some not read | 已取回到中转站，3 个文件未能读取 | Fetched to Station. 3 files couldn't be read |
| Foot, ask before a folder | 取回 1.2 GB？ · 取回 · 取消 | Fetch 1.2 GB? · Fetch · Cancel |
| Foot, ask before opening | 取回 1.2 GB 后打开？ · 取回 · 取消 | Fetch 1.2 GB and open? · Fetch · Cancel |
| Menu | 取回并打开 · 快速查看 · 取回到中转站 · 复制路径 | Fetch and open · Quick look · Fetch to Station · Copy path |
| Look buttons | 取回 · 取回并打开 | Fetch · Fetch and open |
| Foot, failed | 未能取回：X 未响应 / X 未允许本机查看 / 文件已不存在 / 无法读取此文件 / 文件仅存储在云端 / 文件在取回时发生了更改 / 磁盘空间不足 / 文件超过中转站的大小上限 / 文件太多 / 文件夹中没有可读取的文件 | Couldn't fetch: X isn't responding / X doesn't let this PC view it / The file no longer exists / Can't read this file / The file is only in the cloud / The file changed while it was fetched / Not enough disk space / The file is larger than Station takes / Too many files / The folder has no files that can be read |
| List, one PC alone | 正在搜索 X · 未能搜索 X · X 上未找到与“…”相符的项目 | Searching X · Couldn't search X · Nothing found for “…” on X |
| PC row switch line | 它可以查看本机的监控读数、搜索和取回文件、查看磁盘，不能更改 | It can view this PC's readings, search and fetch its files and look at its drives, but can't change anything |

## Tests (step 2)

- The paths: a relative path, a share, `\\?\`, `\\.\`, `.`, `..`, a stream, a network drive refused. A junction or
  a link asked of, or on the way to a place not served or a share, refused by where it really leads. The places not
  served refused and left out of search hits and folder listings.
- The routes: each refuses a PC not paired or not let view, and one turned off while it worked. `fetch/list` names
  a folder's files by their places, follows no junction, counts what it skipped, answers 413 past its most and 400
  for a drive's root. `fetch/file` answers the bytes with their length and time, 404 for a file gone, stops short
  when the switch is turned off midway. A file only in the cloud is refused, and skipped in a listing.
- The link question: answered by `reply`, none in its time `late`, no Glance `not running`, an elevated Glance
  `elevated`.
- Glance answering: one search at a time, the one waiting replaced, the replaced replied `busy`. A preview over 2 MB
  made smaller.
- The helper searching: a newer `search` ends the older's telling, one search at a time to a PC, the newest waiting,
  the 1.5 s for everything (an address that does not answer uses up the time, not more), `refused` and `late`.
- The fetch: files written whole into the inbox and a receipt that says it is a fetch, a file not as long or as old
  as listed fails it (`changed`) with nothing kept, `stop_fetch` leaves no file and no receipt, two fetches at once
  both whole, the room reserved across fetches and a receiving, a name with `..` from a listing refused, the helper
  started again removing files no receipt names.
- Glance: `gather` with other PCs' answers (groups after this PC's in their order, three each, 显示全部 to 40, one PC
  alone ungrouped), the pick and the look kept by what they are as a group comes, the foot naming PCs not answered,
  the scope back to 所有电脑 at show, a fetch's receipt into the station on its own (not joined, not to the nearby
  folder) and opened only when asked, the asks over 200 MB and 1 GB, a remote row never taken by a local action.
- Live, 270KP and the VM: search both ways, fetch a file and a folder, fetch and open, quick look a picture and a
  PDF, a PC unplugged (named in the foot), `view_me` off (named, refused), a file in `AppData` not found.

# Step 3: the disk organizer on another PC

Agreed in the same mockup (v3): the disk organizer's title gains a PC picker, and another PC's drives are shown there
read-only. Its map, its largest files and its lists by type and by time are that PC's, read from that PC's index on
that PC, a folder at a time as it is opened (never the whole tree at once). Nothing on that PC changes: the place
things are gathered in to go is a line saying so, and a file may only be fetched into the station or its path copied.

## What it does

### The PC picker

- Beside the title 磁盘整理, a button: the monitor icon, the PC shown (本机, or a paired PC's name), a chevron. It is
  there only while some paired PC may be viewed. Its menu: 本机, then each paired PC but those whose last hello
  reached them and said they do not let this PC view them (as search's scope, a PC not reached is offered, marked
  未连接, and tells why as it is asked), in the order they were paired, the one shown marked. (The mockup showed this PC's own name. 本机 is what search's
  scope and the glossary call it.)
- Another PC chosen: its drives are the tabs (those on its disks that its search reads, by their letters), shown at
  the one last shown of that PC while the settings window is open, else its system drive (else the first). Its use (已用, 共, 可用, 回收站) is told at the right as this PC's is.
- The settings window opened anew shows this PC (as the panel does). Search's 在磁盘整理中查看 on another PC's
  folder (added to the menu of a paired PC's folder now) opens the organizer on that PC at that folder.
- A paired PC removed, or no longer letting this PC view it, while it is shown: the organizer turns back to 本机.

### Read-only

- The foot (where things are gathered to go): the eye icon, 正在查看 X 的磁盘, under it 清理只能在那台电脑上进行。
  右键文件可以取回到中转站或复制路径。
- None of what changes a drive is offered: no add or release tools on a block or a row, no dragging, no 全部加入, no
  emptying the Recycle Bin, no 读取此驱动器. A double-click shows nothing in File Explorer (that PC's files are not
  this PC's). A system item's card (the page file, hibernation, restore points, the component store, what is not
  listed, the Recycle Bin) tells what it is, without its buttons (they open this PC's pages, or act on its drive).
- Right-click a file (a block, or a row of the largest files): 取回到中转站, 复制路径. Right-click a folder: 复制路径.
  A folder is fetched from search (where its size is asked about first).
- Fetching a file: as search's 取回到中转站 (a file only kept is never asked about first, see step 2). The foot's
  second line tells it: 正在取回「name」 with how far it is and 停止取回 at its right, then 已取回到中转站 (3 s), or
  未能取回：why (as search's foot says it). Several at once: the last started is told.
- The filters, the legend, the tabs of the lists and lighting by type or by time work as on this PC (each asked of
  that PC anew, as this PC's are read anew).

### What a paired PC is shown of a drive

What is not served (see "What a paired PC may read": a folder, or a file or folder whose name starts with a dot
directly in the user's profile folder) is shut: shown as one block, its name, its size and the kinds it holds by
colour, and nothing more of it (not how many files it holds, nor when they were written, nor how large the largest
is), nor do the folders above it or the rest it is drawn in tell more of it (they count its size and kinds alone, as
the drive's survey for paired PCs sums them up, and the Recycle Bin's size is told without its count). Nothing in a
shut folder is drawn, listed among the largest files, or counted in the lists by type and by time
(their sums are of what may be read), nor lit. It is not entered: a click tells, in its card,
其他电脑无法查看此文件夹中的内容 (a shut file: 其他电脑无法取回此文件), and its menu holds 复制路径 alone. A focus
asked within one is answered as the folder closest above it that may be read, from its start (`after` let go of). The
drives answered are only those on a disk of that PC's (as fetching's rule is): a network drive of that PC's is not.

Glance elevated answers none (403 `elevated`), as search.

## The channel (step 3)

One route more under `/api/glance/v1`, for a paired PC it lets view it (403 `not paired` or `not allowed`, checked
again before it answers, `viewed` noted), answered by Glance (asked by the helper over the link as `search` is:
`{"kind": "question", "id", "question": {"disk": {...}}, "until_ms"}`). A drive asked that is not among those the
answer tells (a network drive, asked by its letter) is answered `nowhere`, not read.

| Route | Answer |
| --- | --- |
| `POST /disk` `{"root", "focus", "after", "filter", "light", "area", "known"}` | `{"drives": [{"root", "label", "total", "free", "found", "ready", "system"}], "state", "shown", "stamp"}`: that PC's drives, and what the organizer shows of `focus` on the drive at `root`. `state` is `drives` (`root` none: the drives alone), `shown` (`shown` is the organizer's reading, `stamp` its SHA-256), `same` (`known` is the `stamp` of what it would show now), `listing` (the drive's files are found still) or `nowhere` (no such drive searched). 413 `too large` (see below). 503 `late`: not answered in 15 s. 503 `index off`: its file index is off. |

- `shown` is the reading as JSON, deflated, in base64: the crumbs, what is shown of the folder (past `after` in its
  order), the tree as far down as a map of `area` square DIPs could draw (each node's place, name, what it is, what
  it holds, its children, whether they are drawn), each node's system item and whether it is shut, in OneDrive or in
  the Recycle Bin, the lists (filtered by `filter`, lit by `light`: the folders and rests lit only of those sent), the
  survey's time and when files are old, the drive's size, what is free and its Recycle Bin's size, and the reading's
  generation (`replaced`: the run's own random start and its index's count, so a place told before a restart or an
  index put anew is never taken for one of now). The nodes' paths are not sent: the PC viewing makes them from the
  focus and the names. A row of the largest files carries its path (its folders need not be drawn).
- Measured on the 9950X's C: (540 000 folders, surveyed in 0.6 s), for a map of 438 000 square DIPs: its root 41 000
  nodes, `Users` 40 000, `Windows` 31 000. `Users` is 6.3 MB as JSON, 1.35 MB deflated (level 6, 140 ms), 1.8 MB in
  base64. `area` is taken from 10 000 to 1 000 000 square DIPs (a map larger than that is drawn from a tree copied
  for 1 000 000: what would be one to two square DIPs is drawn with the rest it is in): what is measured above stays
  well under the link's 8 MB line. The area bounds what is copied only as the drive's files are (a long chain of
  folders holding one large file is copied whole), so the size is checked as it is made: over 64 MB as JSON, or 8 MB
  as the line, it is answered 413 `too large` (told as failed).
- `stamp` is taken of the JSON before it is deflated: `same` costs no deflating.
- The ask is checked by the helper (`root` a drive letter's root or none, `focus` absolute and plain under `root`,
  `after` 64 ranks at most, `area` a number, `light` a kind, an extension of 16 characters at most (none: those not
  listed) or an age 0 to 5,
  `known` 64 hex digits or none), else 400 `not understood`.
- Glance answers one disk ask at a time, on a thread of its own (the newest waiting, an older one waiting replied
  `busy`). It keeps one drive's survey for paired PCs (apart from its own organizer's), let go of a minute after the
  last ask, or as another drive is asked. A survey is made anew as the drive changed since (as its own organizer's),
  at most every 5 s: an ask sooner is answered from the survey kept. (A survey costs what the organizer's own does:
  0.6 s of one core for C: above, its folders' sums in memory.)

### On the PC viewing

- The organizer's reading thread, for another PC, tells the helper `disk { job, pc, ask }` and is told
  `disk_read { job, pc, answer }` or `disk_unread { job, pc, why }` (`not_reached`, `late`, `refused`,
  `not_running`, `elevated`, `too_large`). The helper keeps one ask going to a PC at a time: a newer one breaks it
  off (its answer is not waited for) and goes next, an older one waiting let go of. `focus` is checked as written
  alone (that PC's drives are not this PC's).
- What comes is checked on the reading thread before it is laid out (inflated to 64 MB at most): at least one node,
  the first the folder shown, each node's children after it, in range and belonging to it alone, a file holding
  nothing, each name as its kind wants (a file's or a folder's one plain name, no `\`, `/`, `:`, and not `.` or
  `..`, a rest's and what is not listed none), the paths made of them 64 MB at most in all, each node's own lists
  (shut, OneDrive, Recycle Bin, system item) as long as the nodes, the crumbs leading from the drive's root to the
  focus under `root`, each row's path under the focus and plain, sums that add up without overflowing. Anything else
  is taken as no answer (无法读取 X 的磁盘).
- `same` is taken only where the reading it names is still held, the drives it tells taken even so. Each answer is
  taken only for the job and the PC asked last.
- While that PC is shown, its drive is asked again every 10 s with `known` (unchanged, a short line each way). An
  ask going holds the next: none is asked again while one waits, and a newer ask (the user moved) takes the place
  of one waiting. A drive changed is moved to as this PC's are. The link gone, what waits is told `not_reached`.
- Failed: the map's card says why, as the panel does (无法连接 X · X 不允许本机查看 · X 上的 Glance 未运行 ·
  X 上的 Glance 以管理员身份运行 · 无法读取 X 的磁盘), with 重试 and 查看本机.

## Copy (step 3)

| Where | 中文 | English |
| --- | --- | --- |
| PC picker, list | 本机 · X | This PC · X |
| Foot, read-only | 正在查看 X 的磁盘 · 清理只能在那台电脑上进行。右键文件可以取回到中转站或复制路径。 | Viewing the drives of X · Cleanup can only be done on that PC. Right-click a file to fetch it to Station or copy its path. |
| Foot, fetching | 正在取回「name」 · 停止取回 | Fetching “name” · Stop fetching |
| Foot, fetched / failed | as search's foot (step 2) | as search's foot (step 2) |
| Menu | 取回到中转站 · 复制路径 | Fetch to Station · Copy path |
| Shut, its card | 其他电脑无法查看此文件夹中的内容 · 其他电脑无法取回此文件 | Other PCs can't view what's in this folder · Other PCs can't fetch this file |
| Map card, failed | 无法连接 X · X 不允许本机查看 · X 上的 Glance 未运行 · X 上的 Glance 以管理员身份运行 · 无法读取 X 的磁盘 · 重试 · 查看本机 | Can't reach X · X doesn't allow this PC to view it · Glance isn't running on X · Glance is running as administrator on X · Can't read the drives of X · Retry · View this PC |
| Search menu, a paired PC's folder | 在磁盘整理中查看 | Show in Disk Organizer |

## Tests (step 3)

- Glance answering: a folder not served drawn as one block not opened, its files in no list and in no sum, a focus
  asked within one answered as the folder above it. `same` for what is unchanged, `shown` once it changed. One ask at
  a time, the older waiting replied `busy`. The survey let go of after a minute. The answer round-tripped (deflated,
  inflated, read back as it was).
- The answer checked: a child before its node, a node in two folders, a name with `\`, `..` or `:`, crumbs not
  leading to the focus, a focus off `root`, too much inflated, each refused.
- The helper: the ask's checks, one ask to a PC at a time, the newest waiting, the 15 s.
- The organizer on another PC: no tool that changes anything drawn or hit, the foot's line, the menus, the fetch
  told in the foot, the picker's list and turning back to 本机 as a PC is removed.
- Live, 270KP and the VM: each views the other's drives, enters folders, filters and lights, sees `AppData` as one
  block, fetches a file, a PC unplugged (told), `view_me` off (told).

# Step 4: another PC's time module, its playing and sound controlled

Asked by the owner on 2026-11-30: a PC's panel shows another PC's 时间 module too, and its play, pause, previous,
next, the track's position, the volume and mute act on that PC ("my other PC plays music: I want to skip a song or
turn it down from here"). The panel is no longer read-only: these alone act on the PC shown, as that PC lets this one.

## What it does

- The remote page shows the 时间 module where this PC's choices show it (its items as this PC's switches say),
  drawn from the PC shown: its clock (in its own time zone), what plays there and how far in, its volume and its
  output's name. Its lyrics are not shown (they are this PC's to look up), nor anything else that is this PC's own
  (the AI tools, the station, the workbench).
- Previous, play/pause, next, the next player (where several play), the volume's slider and wheel, mute, and the
  track's slider act on the PC shown, as they do here: what is pressed shows at once, and what that PC then says
  stands.
- The output's name opens that PC's sound page, as this PC's does here (asked by the owner on 2026-11-30: the
  arrow was drawn, and opened nothing): its outputs, the one played on, its programs on it, how loud each is and
  sounds now, their pictures. Where that PC lets this one control it, an output pressed plays there, a program's
  track and mute set it there (shown at once, then as that PC says). Where it does not, the page shows them alone,
  nothing on it lit or pressed. Turning to another PC closes it.
- A PC that does not let this one control it: its time module is shown, and its controls take no press and draw no
  hover (as the rest of a remote page).
- The devices page: a PC paired gets a third switch, 可以控制播放和音量 / Can control playback and volume, under
  可以查看本机, on by default (pairing already compares digits on both PCs). It acts only while viewing is on, and
  is drawn dimmed and does nothing while viewing is off. The row's summary adds 可控制播放 where it is on and viewing
  is on.

## The channel (step 4)

The helper of the PC shown reads what plays and its sound itself (as it does for a phone), and does what is asked
of them itself: Glance on that PC is not asked (it may run elevated, or be busy, or not run).

- `Paired` gets `control_me` (default true), set by `paired <fingerprint> control on|off` as `view` is. (Multi-PC
  ships first in 0.5: no pairing made under the read-only contract exists outside tests, so none is given control
  it was not given at pairing.)
- `GET /panel` and `GET /panel/next` answers carry `"playing"`: `{ "t", "age_ms", "title", "artist", "album",
  "app", "playing", "timeline": { "at", "length", "rate", "seekable" } | null, "players", "volume" | null, "muted",
  "output" | null, "offset_min", "control" }`, read as the helper answers (after `next`'s wait: a reading serves
  the answers asked within 300 ms): `t` when it read them, its own clock (ms since 1970), `age_ms` how long before
  the answer that was, `rate` how fast the track plays, `players` how many programs tell Windows what they play,
  `output` the default output's name, `offset_min` its time zone's offset from UTC now (minutes), `control`
  whether it lets the asker control it (`view_me && control_me`). Texts at most 256 characters (cut).
- `POST /control` `{ "do": "play" | "pause" | "previous" | "next" | "player" }` | `{ "volume": 0..=100 }` |
  `{ "muted": bool }` | `{ "seek": seconds }` (0 to a day), exactly one: for a PC paired with `view_me` and
  `control_me` (else 403 `not allowed`), anything else 400. One control at a time on that PC: one waits its turn
  2 s at most (then 503 `busy`: its asker no longer waits by then), and its switches are looked at again as its
  turn comes (turned off meanwhile, 403: nothing is done). Done as a phone's asks are (`media::ask`, `set_volume`,
  `media::seek`, `follow_next`, and a media key pressed in night mode puts the screens out again, as for a phone).
  `play` and `pause` turn what plays where it is not already so (two PCs pausing it at once leave it paused). Then
  what plays is read again till it shows what was asked (played or paused as asked, another track or player or
  back to the start, the volume or mute as asked, the track near where it was moved), up to 1 s, and answered
  `{ "taken", "playing": … }` (`taken` false: nothing playing took it).
- The PC viewing: Glance tells its helper `control { job, pc, act }` (the act as the body above). The helper keeps
  one control going to each PC at a time, 3 s at most. The last one waiting is replaced by a newer of the same kind
  (the volume, the position: a slider dragged): nothing is done in another order than asked (a position asked
  after a key waits after it). At most 8 wait (more refused). Each is answered to Glance `controlled { job, pc,
  playing | null, taken }` (null: failed, replaced or refused). Glance gone, the controls waiting are dropped, each
  answered null.
- What plays is told to Glance as `playing { pc, playing }` where it changed (but for when it was read), checked
  (each field as it should be, texts cut), with `read` (that PC's clock, as told) and `t` (this PC's clock: when the
  answer came, less `age_ms`).
- Glance keeps each machine's `playing` as told (the newest by `read`: that PC's own clock orders what it read, so
  an answer that crossed a control on the way, read before it, does not undo the control's; a viewing begun anew
  takes what comes first whatever its time), and the controls it asked that are not answered, each given 8 s. While
  any goes, what was pressed shows (the volume, played or paused where it was then, muted, the position), over what
  is told meanwhile, and once none goes, what was told last stands, whichever told it.
- How far in it is: from `timeline.at`, moved on by the time since `t` at its rate while it plays, at most its
  length. The clock: `read` moved on by the time since `t`, shown in `offset_min`'s zone.
- Its controls act only while its readings are current (not on what was last heard of it, dimmed).

### Another PC's sound page

- `POST /sound` `{ "pictured": [key…] }` (at most 256 keys of 1024 bytes, nothing else: else 400), for a PC paired
  with `view_me` (else 403): Glance there answers (as it runs, elevated too: its sound holds nothing of the user's
  files) `{ "outputs": [{ "id", "name", "via": "bluetooth" | "usb" | { "card" }, "form", "charge": device | null }],
  "current", "apps": [{ "key", "name", "file", "level", "muted", "sounding", "system" }], "read", "peaks":
  { key: 0..=1 }, "pictures": { key: { "w", "h", "pixels" } }, "since", "n" }`, the pictures (48 px BGRA, base64) only
  of the programs not among `pictured` and made by then, 24 at most. `since` (when that Glance started, ms since 1970)
  and `n` (how many readings it told before since) order its readings: the PC viewing shows a reading only where it is
  newer than the one it shows (its answers may come in another order: a set and the reading asked before it). The
  helper adds `"control"` (`view_me && control_me`).
- `POST /sound/set` `{ "output": id }` | `{ "app": key, "level": 0..=100 }` | `{ "app": key, "muted": bool }`,
  exactly so (else 400), for a PC paired with `view_me` and `control_me` (else 403, Glance not asked): Glance does it
  (an output only among its own) and answers as `/sound` does, with no pictures. The helper names the PC asking
  (`"pc"`), and Glance looks at its switches again as it comes to the set (as the paired PCs are kept): one turned
  off, or the PC unpaired, while it waited, it is not done (403 `not allowed`), nor is one come to after the helper
  stopped waiting (503 `late`). `/control` likewise tells what plays after it only to a PC still let view.
- The PC viewing: Glance tells its helper `sound { job, pc, ask }` while the page is up, one at a time, again 250 ms
  after each answer (a reading of its levels moving as they sound), and `sound_set { job, pc, set }` as something
  is pressed. The helper keeps one sound ask of each PC going (a newer one breaks it off, as disk asks), and puts
  the sets in turn with that PC's controls (one at a time, a newer level of the same program or a newer output
  replacing one waiting). Each is answered `sound_read { job, pc, answer }` or `sound_unread { job, pc, why }`.
- Glance checks what came (each field as it should be, at most 64 outputs and programs, texts at most 512 bytes,
  pictures whole), keeps the pictures by key, and shows what was set over what is read till its own answer comes
  (4 s at most). Nothing read and the ask not answered: 无法读取 / Cannot be read.

## Copy (step 4)

| Where | 中文 | English |
| --- | --- | --- |
| PC row switch | 可以控制播放和音量 | Can control playback and volume |
| PC row switch hint | 关闭后，它只能查看本机的播放和音量 | When off, it can only see what's playing on this PC and its volume |
| View switch hint (amended) | 它可以查看本机的监控读数、搜索和取回文件、查看磁盘 | It can view this PC's readings, search and fetch its files and look at its drives |
| PC row summary | 可控制播放 | Can control playback |
| Another PC's sound page, not read | 无法读取 | Cannot be read |

## Tests (step 4)

- The helper: `/control`'s checks (each act, out of range, not allowed with either switch off, not paired), a
  control answered once what plays shows it, one waiting its turn not done once its switch is turned off, busy
  past its wait, the answers' `playing` (`control` as the switches say, texts cut), the viewing's `playing` told
  where it changed, the controls' queue (one at a time, the last waiting volume replaced by a newer, a position
  after a key kept after it, each answered).
- Glance: the remote time lane drawn from the machine's `playing` (its clock in its zone, what plays, the output,
  no lines, none till it is known), the presses on a remote page kept where it lets this one control it and not
  where it does not (the output's name either way), what is pressed shown at once and not undone by an older telling or an
  older control's answer, the position moved on at its rate while it plays.
- Another PC's sound page: `/sound`'s and `/sound/set`'s checks (each set, out of range, not allowed, Glance not
  asked then), `control` as the switches say, the sets in turn (a newer level of one program replacing one waiting,
  a mute never), the answer read as told and nothing of one not as told, what is set shown over what is read, and
  its page pressed only where that PC may be controlled.

# Step 5: another PC's history

The history's page (Settings, 历史记录) shows a paired PC's readings of the last day as it shows this PC's: picked
beside the title as the disk organizer's PC is, read-only (its switch to record is a line saying whether it records),
from the PCs that let this one view them (the same `view_me` switch).

## What goes

What a PC keeps of a day (a slot each second, the busiest programs each five seconds) stays on it. What the page draws
of the range looked at is what is asked for and sent (`ui::history::looked`): the chart's columns (as many as the
chart is wide, each reading's mean, its latest second and how far apart readings were taken then), each reading's
least, mean and most over the range, each column's strongest limit and how long each held a part back, the range's
last second, the stops of the day with the last second before each, the day's strip's lines (a point every two
pixels) and the busiest programs asked for (of the five seconds picked, the latest in the range, or over it). As
many columns for a day as for ten minutes: with every reading kept, about 16 KB for ten minutes and 80 KB for a day
as it goes (deflated, in base64; `an_answer_for_a_day_is_a_charts_width`). The PC asking draws it as it draws its own (the same
`Looked`, made by the same `look`): under the pointer, the chart's own column.

## The channel (step 5)

| Route | Answer |
| --- | --- |
| `POST /history` `{"from", "till", "bucket_s", "day_from", "strip_s", "lines", "picked", "over"}` | `{"recording", "looked"}`: whether that PC records, and what it shows of the range from `from` till before `till` (seconds since 1970) in columns of `bucket_s` seconds, its strip from `day_from` in points of `strip_s`, the readings `lines` chosen (by their keys, as the settings keep them), the busiest programs of the second `picked` (none: the latest) or `over` the range. `looked` is JSON, deflated, in base64. 413 `too large`. 503 `late`: not answered in 5 s. |

- The helper takes the ask as it is said (eight fields, numbers a second may be, at most 64 keys of 64 printable
  bytes), and Glance what they say together: a range within a day in at most 4096 columns, a strip of at most 4096
  points, each reading once, the second picked in the range. A reading it does not know (of a newer Glance) is passed
  over, as one it does not know in what came.
- Glance answers it even elevated (its readings and programs' names hold nothing of the user's files), one at a time,
  the newest waiting, keeping what it read of its history for a minute after the last ask (read on as it is kept,
  what Windows logged read again every five minutes).
- The PC asking checks what came against what it asked: its first column and their count, its latest seconds within
  their columns, its numbers numbers, its stops, programs and strip points no more than are kept. Not sound, nothing
  of it is shown (无法读取).
- A helper that does not know the route answers 404: told `old`, the page says that PC's Glance is out of date.
- The page asks as its range or what it shows changes, at once (the ask waited for let go of, what comes of it not
  taken); where it only slides on with the day (a range following the present, the strip's day), every 2 s. Each ask
  is numbered: what came of an older one, an answer or a failure, is passed over. An answer to what was asked another
  way is drawn faded till the answer to the newest comes.
- Not answered, it is asked again as the panel asks a PC it views: 2 s after it failed where it was not reached or
  late, else 10 s; 重试 asks at once. Its notice shows meanwhile, the picker marked with a red dot.
- A PC asked what it did not understand (400) is told unreadable, not refused.
- What came is checked against the day asked about too (each time it tells within a day either side of it, a stop's
  last second before it and its first after on either side of it), its strip from the point asked, its programs of the
  five seconds asked (none over the range), each part's limits once each. The latest 64 stops of a day are sent, of
  each its fatal errors and as many corrected as there is room for (64).
- However wide the window, no more than 4094 columns are asked (a column holds more seconds then).
- The panel's mark of this PC's stop shows this PC's history, whatever PC the page showed.

## Copy (step 5)

| Where | 中文 | English |
| --- | --- | --- |
| Picker | 本机 | This PC |
| Recording line | {name} 的历史读数 | History of {name} |
| Recording line, what is kept | 每秒记录的温度、功耗、频率、占用与风扇转速，以及每 5 秒记录的最忙的程序，保留最近 24 小时，保存在那台电脑上 | Temperatures, power, clocks, load and fan speeds recorded every second, and the busiest programs every 5 seconds, for the last 24 hours, kept on that PC |
| Recording line, state | 正在记录 / 已关闭记录 | Recording / Recording off |
| Reading | 正在读取 {name} 的历史记录 | Reading the history of {name} |
| Not answering | {name} 未响应 · 那台电脑可能已关机、休眠或断开了网络。 | {name} isn't responding · It may be off, asleep or disconnected from the network. |
| Not allowed | {name} 不允许本机查看 · 在那台电脑的设置中，进入「设备」页，为本机打开「可以查看本机」后即可查看。 | {name} doesn't allow this PC to view it · On that PC, open Settings, go to Devices and turn on “Can view this PC” for this PC. |
| Glance not running | {name} 上的 Glance 未运行 · Glance 在那台电脑上运行后即可查看。 | Glance isn't running on {name} · It can be viewed once Glance runs on that PC. |
| Older Glance | {name} 的 Glance 版本较旧 · 查看其他电脑的历史记录需要 0.5.6 或更新版本。那台电脑更新后即可查看。 | Glance on {name} is out of date · Viewing another PC's history needs version 0.5.6 or later. It can be viewed once that PC is updated. |
| Not recording, nothing kept | {name} 未记录历史读数 · 那台电脑的历史记录已关闭，没有可显示的读数。在那台电脑的设置中开启后即可查看。 | {name} isn't recording readings · Recording is off on that PC and nothing was recorded. It can be viewed once recording is turned on there. |
| Not readable | 无法读取 {name} 的历史记录 | Can't read the history of {name} |
| Buttons | 重试 / 查看本机 | Retry / View this PC |
| View switch hint (amended) | 它可以查看本机的监控读数和历史记录、搜索和取回文件、查看磁盘 | It can view this PC's readings and history, search and fetch its files and look at its drives |

## Tests (step 5)

- `ui::history::looked`: what a PC sends for an ask is read back as what it made (a range with a stop, a second
  picked, programs over the range); the second under the pointer is its column's (in a gap, the last before it); the
  programs told are those asked for; what does not fit the ask, or is no number, is not read, a newer Glance's
  reading passed over; the asks a PC may be asked.
- `pcs::history`: an ask goes and is read back as it went (a newer reading passed over, each field out of range not);
  an answer is read for its ask and not for another, cut, or without what it holds.
- The helper: `/history`'s ask taken as it is said and nothing else.
- Pictures (`draws_another_pcs_history`): a paired PC's page as it answered, its menu, and each notice.

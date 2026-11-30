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
  (see *Read-only while remote*).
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
   name, "port": A's nearby port, "addresses": [where else A is reached]}`. B requires a certificate presented and
   the port (else 400), and knows A by the certificate from then on (A's fingerprint is the one it presented, never
   one it says). Allowed, B keeps A reached where it found A nearby, then where A asked from at that port, then the
   addresses A told: B need never have found A nearby (no multicast across a NAT or between networks). B holds one pairing at a time (another is answered 409 `busy`) and gives it up
   90 s after begin. B draws nB, 32 random bytes, and answers `{"id": random, "commit": hex(SHA-256(nB)), "alias":
   B's name}`.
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
{ "fingerprint": "AB12…", "alias": "WEIYI-270KP", "view_me": true, "files": true,
  "since": 1764331200, "viewed": 1764332160, "addresses": ["10.0.0.144:53320", "[2001:da8::1c]:53320"] }
```

- `view_me`: it may view this PC. Off, every `/api/glance/v1` request of its is answered 403 `not allowed`.
- `files`: what it sends is taken without asking (as a trusted device's, see `Kept::trusts`), while receiving is on.
- `viewed`: when it last viewed this PC (seconds), written at most once a minute.
- `addresses`: where it was last reached, the one that last answered first (as a device added by its address).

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
| `GET /hello` | a paired PC | `{"alias", "pair": 1, "view": bool, "addresses": [...], "loads": {"cpu", "gpu"}}`: `view` says whether the asker may view this PC, `loads` (only where it may) the latest CPU and GPU load (%) Glance left for phones (`reads::read`), `addresses` where this PC is reached. |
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
- What a lane does when pressed (ending a program, the media and volume controls, the microphone's mute, a drive
  opened in File Explorer, the devices' and WSL's and Docker's actions) does nothing, and is drawn without its
  hover. What only this PC can say (what plays, the volume, the AI tools, the station) is not drawn in the remote
  page: those lanes are left out.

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

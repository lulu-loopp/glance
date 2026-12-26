# Across networks (P2P)

Paired devices reach each other wherever each is: a phone on mobile data controls the PC at home, a PC at work views
the one at home, as they do on one network. There is no switch: a paired device is reached across networks as it is
nearby. Only devices paired (in person, on one network or by the code) are ever reached so, and what they say to each
other is what they say on one network, over the same HTTPS, pinned to the same certificates.

Nothing goes through a server but the two devices' addresses. Glance's server (the introducer, `meet`) tells each
device where the other is, and the two then reach each other directly. Where no direct way is found, the device is not
reached and says so. A relay carrying the data is not part of this design (see "Not reached").

## Measured (2026-12-10, `p2p/probe`)

| Network | Mapping | Ports given | IPv6 |
| --- | --- | --- | --- |
| Home broadband (Comcast, the 9950X, the 270KP, a phone on Wi-Fi) | one outside port per socket | the socket's own | global, inbound allowed after an outbound packet |
| T-Mobile mobile data (464XLAT) | one outside port per socket | random | global, the same |

A punch between a phone on T-Mobile data and the 9950X at home went through every time: IPv4 in 30 to 270 ms, IPv6 in
17 to 27 ms, one or two of 80 packets lost after. STUN servers answering from the US: Cloudflare and Google (30 ms),
Xiaomi, Bilibili, Mango TV, Douyu (230 to 280 ms). Tencent's (`stun.qq.com`) never answered. Not measured yet: mobile
data in China, campus and company networks, where a new outside port for each destination is likelier.

End to end through the deployed introducer (`p2p/examples/meet.rs`: knock, punch, QUIC tunnel, HTTP through it),
the 270KP at home owning its room:

| Knocker | Path | Knock to tunnel up | Through the tunnel |
| --- | --- | --- | --- |
| the 9950X, same network | IPv6 | 280 to 460 ms | 26 MB/s (QUIC on Windows, no GSO) |
| the OPPO on T-Mobile data | IPv6 | 570 to 960 ms | first request 50 to 70 ms, 1.4 to 8.4 MB/s |
| the OPPO on T-Mobile data, IPv4 alone | IPv4, both behind NAT | 640 to 870 ms | the same, 2.1 to 4.3 MB/s |

## The parts

1. **The introducer** (`meet`, a Cloudflare Worker with a Durable Object per room, beside the site). Knows rooms by a
   number that tells it nothing of the device, forwards sealed messages, keeps nothing once a socket closes.
2. **Candidates and the punch** (`p2p` crate): where this device may be reached (its LAN addresses, its global IPv6
   ones, the IPv4 address and port a STUN server saw its socket as), and both sides sending to all of the other's at
   once from one socket.
3. **The tunnel** (`p2p` crate): QUIC over the socket the punch went through, both sides presenting the certificates
   they are paired by, pinned. Each QUIC stream carries one TCP connection to one of the device's services, so the
   existing clients and servers (the nearby channel, the phone channel) run over it unchanged.
4. **Using it**: the helper's paired-PC hellos and requests, then the phone app (the same crate through JNI).

## The introducer

### Rooms and what a device tells its paired devices

Each device draws a meet secret `S` (32 random bytes) once and keeps it beside the certificate it is paired by (the
helper's `meet-secret`, the app's own on a phone): lost with it, a new one is drawn, and paired devices learn the new
room with their next hello. From it:

- `T = HMAC-SHA256(S, "glance-meet-1 owner")`: the room's owner token, never told to anyone but the introducer.
- `R = hex(SHA-256(T))`: the room. The introducer knows a room by it and checks an owner by `SHA-256(T) == R`.
- `K = HMAC-SHA256(S, "glance-meet-1 seal")`: the room's key, sealing what is said through the room.

A device tells `R` and `K` (never `S` or `T`) to the devices paired with it, over the channels already authenticated:
a PC in its `hello` answer (`meet: {room, key}`), the helper to a paired phone's app in each of its signed answers
(`meet`: `{room, key, fingerprint}` sealed by the key it is paired by, as what is held for it is, in hex: the phone
channel is plain HTTP, and `fingerprint` is the certificate the PC presents across networks, its nearby one). So a
paired device can knock at the room but not take it, and the introducer can route what is said but not read it.

### The owner's socket

The device whose room it is keeps a WebSocket to `wss://glancepc.com/meet/v1/room/<R>` open while the helper runs,
its first message `{"owner": hex(T)}`. A second owner of the same room takes the first one's place (the device
restarted, its old socket not yet closed). It sends `ping` every 45 s, answered `pong` by the introducer without waking
the object (the Durable Object's auto-response), which also keeps NAT mappings on the way open. It reconnects after 1,
2, 4 up to 60 s while it cannot.

### A knock

The device that wants to reach (the knocker) asks `POST /meet/v1/room/<R>/knock` with a sealed body. The introducer
passes it to the owner's socket as `{"knock": id, "sealed": ...}` and holds the request till the owner answers
`{"answer": id, "sealed": ...}` (10 s at most), then answers the knocker with the owner's sealed body. No owner
connected: 404 `absent`. Not answered in time: 504.

Sealed is ChaCha20-Poly1305 under `K`, a random 12-byte nonce before the ciphertext, the room as associated data. The
knock says `{v: 1, id, at, from, candidates}`: a random id, the time (ms since 1970), the knocker's certificate
fingerprint and where it may be reached. The answer says `{v: 1, id, candidates}` or `{v: 1, id, refused}`. An owner
takes a knock only from a fingerprint paired with it, said less than 60 s ago, an id not seen in that time.

### The room between two paired PCs

A room told in a hello is learnt only by a PC that reaches the other once, both told of rooms by then. Two PCs paired
before that, or updated once they were on two networks, never do. So each PC keeps, beside its own room, one for each PC
paired with it, whose secret both draw with nothing said between them (`Secret::between`):

`S = HMAC(HMAC("glance-meet-1 machines", Mo ‖ " " ‖ Mk), "glance-meet-1 between " ‖ Fo ‖ " " ‖ Fk)`

`Fo`, `Fk` are the owner's and the knocker's certificate fingerprints, `Mo`, `Mk` their machines (128 bits, told over
pinned TLS to a PC pairing or paired alone, and kept with a pairing, see `pair::machine`). It takes that PC's knocks
alone. A PC knocks at the room it was told first and, absent there, at the one between them: so a PC that drew its
secret anew is found too. The hello through the tunnel then tells the room as ever. The fingerprints are announced on a
network and are no secret, the machines are: who knew both of both could keep a room empty or see the addresses said
there, and still not make a tunnel, which takes the paired certificates alone.

A PC whose own room was never learnt, absent, is said `unmet`: it is off, or its Glance too old to keep the room between.

### The room for a phone

A phone paired before its app knocked, or updated away from the PC, never learnt the PC's room either. The PC keeps one
for each paired phone's app, its secret made from the key they are paired by (`S = HMAC(key, "glance-meet-1 phone")`,
`Secret::phone`). The phone knocks there with no candidates (`meet::introduce`), and is answered the PC's room, its key
and the certificate it presents (`meet` in the answer). What the knock says is sealed by what only the two can make, as
the phone channel's requests are signed: the certificate it is `from` is trusted as one told by `/v1/nearby/trust`. The
phone then knocks at the PC's room as ever. It asks there again where the PC is absent in the room it knows.

### What the introducer keeps

Nothing written. A room's object holds its owner's socket and the knocks in flight in memory, and is gone once both
are. Cloudflare's logs keep requests as for the site (the room, the address asked from). The privacy note says so.

## Candidates and the punch

Each side opens one UDP socket for the punch (dual-stack where it can) and gathers, in this order:

- its global IPv6 addresses (`2000::/3`, as "By address" chooses them) with the socket's port,
- the IPv4 address and port the first STUN server to answer saw the socket as,
- its LAN IPv4 addresses with the socket's port (two devices on one network).

The knocker gathers before it knocks, the owner as it takes the knock. Both then send a punch to each of the other's
candidates every 50 ms for 5 s: `HMAC-SHA256(K, "glance-punch" ‖ knock id)` cut to 16 bytes (a packet that does not
begin with it is not taken), a byte saying whether the sender has heard the peer yet, and 4 random bytes the sender drew
for this punch (a packet with a side's own is its own come back to it, and is not taken). A side that receives a punch sends one back to where it came from. The first candidate pair a punch
comes back through is the path, IPv6 first where both went through at once. The STUN servers asked are Cloudflare's,
Google's, Xiaomi's and Bilibili's, the first to answer taken.

The two do not begin together: the owner punches as it answers, 0.3 to 2 s before the knocker has its answer. Its
punches would so reach the knocker's NAT before anything was sent out there, which some NATs keep against the path: what
is then sent out to the owner leaves by another port than the one told, and nothing goes through. Measured 2026-12-26, a
PC behind a TP-Link router and a provider's modem in China knocking at the 9950X: 0 of 8 went through, and 4 of 4 the
other way. So the owner's punches first go 5 hops alone (`punch::Opening`), for 3 s at most or till the knocker is heard:
they open its own NATs (a home router, a modem, the provider's NAT stood within 4) and end short of the knocker's (more
than 8 away). The knocker's are then the first to arrive, through what was opened. So, 18 of 18 went through, at each of
2, 3, 4, 5, 6 and 8 hops. A phone on China Mobile data knocking at that PC: 0 of 5 before, 5 of 5
since. An owner of an earlier version still begins with whole punches.

Where a side's STUN servers see its socket at different IPv4 ports (its NAT gives a new outside port for each
destination), it tells the ports they saw (`ports` in its knock or answer), and the other side sends to 32 more ports
as well: those after the highest seen, by the smallest step between them, at the address they were seen at. A NAT
handing out ports in turn gives the socket's mapping toward the other side one of them, its next ones taken meanwhile
by whatever else was sent. One handing them out at random is not reached so, nor are two such NATs together: how often
each happens is counted (see "Not reached").

## The tunnel

QUIC (`quinn`, MIT/Apache) over the socket the punch went through: the knocker connects, the owner accepts. Each side
presents the certificate it is paired by (a PC its nearby certificate, the phone the app's client certificate), and
each takes only the other's pinned fingerprint. Keep-alive every 15 s (mobile networks drop a UDP mapping after 30 s
of nothing). A PC keeps the tunnel it made while its hellos go through it, and lets it go once a hello reaches the
other PC at one of its addresses (or the pairing is removed). An owner keeps one tunnel from each device, the newest.

A stream begins with one byte, the service: 1 the nearby channel (the helper's HTTPS listener, `/api/glance/v1` and
LocalSend), 2 the phone channel. The owner connects to that service on `127.0.0.1` and copies both ways. The knocker
listens on `127.0.0.1`, an ephemeral port per service, and opens a stream for each connection accepted: its existing
client asks that port in place of the device's address as before (over HTTPS pinned, or the phone channel's requests
signed), so what is inside the tunnel is the same as on one network.

The owner connects to its services from `127.0.0.2`, so they tell what came across from what the device asks of
itself (from `127.0.0.1`, where the phone channel takes Glance's own key). Nothing in them trusts `127.0.0.2` more than
another address: every route of the nearby channel takes the certificate presented, every phone request its
signature. The counts per caller (16 at once) count everything across as one caller. Which service a device may reach
is asked again for each stream: a PC reaches the nearby channel alone, a paired phone's app both, and a device no
longer paired nothing.

## Using it

- **Paired PCs** (`remote/src/nearby/across.rs`). The helper keeps its room while nearby transfer runs, and tells it
  in each hello's answer. A hello not answered at any of the PC's addresses knocks at its room, and once the tunnel is
  up the PC is asked through it first (the dot, the readings, search, the disk organizer, sound, fetching) till a hello
  reaches it at an address again. Viewing a PC not reached at its addresses knocks too. One knock at a time for each
  PC, and one not reached is knocked at again no sooner than 50 s after. The tunnel's port is never kept among the
  PC's addresses. Glance is told why a PC was not reached across networks: `blocked` (no punch went through, or the
  tunnel was not made), `absent`, `unmet`, `refused` or `offline`. Blocked, its page says the two networks do not allow a
  direct connection, and the list of PCs says so under its name.
- **The phone app** (`android/.../Across.kt`, the crate's JNI side in `p2p/android`). The helper keeps its room from
  its start where nearby transfer runs or a phone's app is paired, and from the first request of a phone's app
  otherwise. Its page's look at the PC, not answered at its address nor found on the network the phone is on, knocks
  at the PC's room, and so does sending to it (by itself too) where it is not reached. The tunnel carries the phone
  channel and the nearby channel: the app's requests go to their ports on `127.0.0.1` while it is open, signed and
  pinned as ever. Answering through it, the PC is looked for at its own addresses once a minute, and the tunnel let go
  of once it answers at one. A paired phone's app knocks by the certificate it told the PC (`/v1/nearby/trust`), whose
  key never leaves the system's key store: the tunnel's handshake is signed by asking the app (`tunnel::Key::Held`,
  ECDSA P-256 over SHA-256). The page says why the PC was not reached: the two networks allow no direct connection,
  or it may be off, asleep or offline. The crate is built by the app's Gradle build for `arm64-v8a`, `armeabi-v7a`
  and `x86_64` (cargo with the NDK's clang, Rust's Android targets needed).
- **Knocking** is the crate's alike for both (`way::Ways`): one knock at a time for each device, one not reached
  knocked at again no sooner than 50 s after, each outcome counted once a run.
- **The PC reaching a phone** (a sending held for it) needs nothing new: the phone asks for what is held over the
  tunnel it made.

## Not reached

Both behind NATs that give a new outside port for each destination, no punch goes through. The device then shows as
not connected, its page saying the two networks do not allow a direct connection. How each reach went (through by
IPv6, by IPv4, or not, and how many of the two NATs give a new port for each destination, the owner telling its own in
its answer) is told to `POST /meet/v1/count` and counted by day in the site's database (`meets`, see
`glance-private/migrations/0003_meets.sql`), with no room, device or address: each PC's each outcome once a run of
the helper, however often its hellos knock. It tells how many fail before deciding on a relay.

## Order of work

1. The introducer: the Worker, tested locally (`wrangler dev`), and the `p2p` crate's client of it. Deployed on the
   owner's go.
2. Candidates, the punch and the tunnel, tested between the 9950X, the 270KP and the OPPO on mobile data.
3. The helper: meet secrets, `meet` in hellos, knocking for paired PCs, the outcome counted. (The phone's state and
   the phone channel across come with step 4.)
4. The phone app through JNI: the helper's room kept for phones, its room told to them sealed, knocks by a phone's
   app certificate taken for the nearby channel and the phone channel.
5. Ports guessed for a NAT giving a new port per destination (not measured live: none of the networks at hand gives
   one).

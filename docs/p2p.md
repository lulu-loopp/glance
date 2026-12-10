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

Each device draws a meet secret `S` (32 random bytes) once and keeps it in the helper's configuration (the app's on a
phone). From it:

- `T = HMAC-SHA256(S, "glance-meet-1 owner")`: the room's owner token, never told to anyone but the introducer.
- `R = hex(SHA-256(T))`: the room. The introducer knows a room by it and checks an owner by `SHA-256(T) == R`.
- `K = HMAC-SHA256(S, "glance-meet-1 seal")`: the room's key, sealing what is said through the room.

A device tells `R` and `K` (never `S` or `T`) to the devices paired with it, over the channels already authenticated:
a PC in its `hello` answer (`meet: {room, key}`), the helper to a phone in its signed state answers. So a paired
device can knock at the room but not take it, and the introducer can route what is said but not read it.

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

### What the introducer keeps

Nothing written. A room's object holds its owner's socket and the knocks in flight in memory, and is gone once both
are. Cloudflare's logs keep requests as for the site (the room, the address asked from). The privacy note says so.

## Candidates and the punch

Each side opens one UDP socket for the punch (dual-stack where it can) and gathers, in this order:

- its global IPv6 addresses (`2000::/3`, as "By address" chooses them) with the socket's port,
- the IPv4 address and port the first STUN server to answer saw the socket as,
- its LAN IPv4 addresses with the socket's port (two devices on one network).

The knocker gathers before it knocks, the owner as it takes the knock. Both then send a punch to each of the other's
candidates every 50 ms for 5 s: 16 bytes, `HMAC-SHA256(K, "glance-punch" ‖ knock id)` cut to 16 (a packet that is not
it is not taken). A side that receives a punch sends one back to where it came from. The first candidate pair a punch
comes back through is the path, IPv6 first where both went through at once. The STUN servers asked are Cloudflare's,
Google's, Xiaomi's and Bilibili's, the first to answer taken.

Later (not in the first version): where a side's STUN servers see one socket at different ports (a new port for each
destination), the other side sends to the ports around the one seen as well, and where both do, neither is reached.

## The tunnel

QUIC (`quinn`, MIT/Apache) over the socket the punch went through: the knocker connects, the owner accepts. Each side
presents the certificate it is paired by (a PC its nearby certificate, the phone the app's client certificate), and
each takes only the other's pinned fingerprint. Keep-alive every 15 s (mobile networks drop a UDP mapping after 30 s
of nothing). Closed after 120 s with no stream open.

A stream begins with one byte, the service: 1 the nearby channel (the helper's HTTPS listener, `/api/glance/v1` and
LocalSend), 2 the phone channel. The owner connects to that service on `127.0.0.1` and copies both ways. The knocker
listens on `127.0.0.1`, an ephemeral port per service, and opens a stream for each connection accepted: its existing
client asks that port in place of the device's address, over HTTPS pinned as before, so the TLS inside the tunnel is
the same as on one network.

The services see such connections from `127.0.0.1`. Nothing in them trusts the loopback more than another address:
every route of the nearby channel takes the certificate presented, every phone request its signature. The counts per
caller (16 at once) count the tunnel as one caller.

## Using it

- **Paired PCs.** A hello not answered at any of the PC's addresses knocks at its room, and once the tunnel is up the
  PC is reached through it (the dot, the readings, search, the disk organizer, sound) till a hello reaches it directly
  again.
- **The phone app.** A PC not reached at its addresses or nearby is knocked at, and the app's requests go to the
  tunnel's port. The crate is built for Android (`aarch64-linux-android`, `armv7`, `x86_64`) and called through JNI.
- **The PC reaching a phone** (a sending held for it) needs nothing new: the phone asks for what is held over the
  tunnel it made.

## Not reached

Both behind NATs that give a new outside port for each destination, no punch goes through. The device then shows as
not connected, the hover card saying the two networks cannot be connected directly. Each knock's outcome (went through
by IPv6, by IPv4, or not) is counted by the existing anonymous statistics (`/api/e`), no address or room in it, to
learn how many fail before deciding on a relay.

## Order of work

1. The introducer: the Worker, tested locally (`wrangler dev`), and the `p2p` crate's client of it. Deployed on the
   owner's go.
2. Candidates, the punch and the tunnel, tested between the 9950X, the 270KP and the OPPO on mobile data.
3. The helper: meet secrets, `meet` in hellos and the phone's state, knocking for paired PCs.
4. The phone app through JNI.
5. Ports guessed for a NAT giving a new port per destination.

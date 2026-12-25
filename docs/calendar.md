# Glance calendar: architecture

How the calendar is built: its records, sync, writes, files, accounts, projection, reminders and holidays.

## A. Records and occurrences

- **Authoritative records** (what a source holds, kept whole): `Series` (a recurring master: rule set RRULE/RDATE/EXDATE,
  its own start in its own representation, exceptions keyed by original slot, cancelled slots) and `Single` (a
  non-recurring event). Each with the provider's ids and version (etag / changeKey), and the provider fields Glance must
  carry on a write it did not make (full body, conference data, attendees) kept raw, never shown truncated, never
  written back except as provider-specific field patches.
- **Times as written**: `Start/End = Date(Day) | Zoned(wall, ZoneRef) | Floating(wall) | Utc(instant)`. `ZoneRef` is
  (source, TZID): a VTIMEZONE is scoped to the file that defines it. Instants are derived, never the record.
- **Occurrences** are materialised from records for a range, with a stable `OccurrenceKey = (record key, original
  slot)` (original start as written, never the current start). Half-open ranges throughout: all-day `[first, end)`
  as ICS and Google write it, timed `[start, end)`. A timed event belongs to a local day when
  `start < next local midnight && end > local midnight` (zone-aware midnights), so one ending at 00:00 is not on the
  next day.
- **Recurrence**: RFC 5545 in full: every FREQ and BY part, DTSTART counts first, generated instances that are invalid
  dates or nonexistent local times are skipped and not counted (3.3.10), DTSTART/RDATE/explicit times in a gap use the
  offset before it (3.3.5), RECURRENCE-ID matched by original slot, RANGE=THISANDFUTURE applied, EXDATE/cancelled
  overrides removed. Unknown rule parts make the series "unsupported" (shown as one event at DTSTART with a marked
  reason), never silently reinterpreted. Work is bounded: candidates examined per series and per refresh, a
  truncated expansion marks its coverage incomplete.
- **Zones**: VTIMEZONE in the same file first, else Windows ICU (`icuin.dll`, present since Windows 10 1703, delay-loaded
  and guarded, IANA names, Windows names mapped by `ucal_getTimeZoneIDForWindowsID`), a zone that cannot be resolved
  makes its events "zone unknown": listed with a red dot and the reason, not placed at a guessed time. This PC's
  zone from Windows (`GetDynamicTimeZoneInformation` + `SystemTimeToTzSpecificLocalTimeEx`). A change of the PC's zone
  re-materialises (floating events follow it).

## B. Sync

- **Scopes**: each calendar has one *rolling scope* `[today − 60 d, today + 400 d)` with a cursor (Google syncToken
  with no time filters on incremental calls, Graph deltaLink kept verbatim). When the window has moved more than 30 days,
  or the cursor expires (Google 410, Graph 410 / syncStateNotFound), the scope is rebuilt by a full snapshot, the old
  snapshot stays shown, marked stale, until the new one is complete. Months outside the scope that the user browses are
  *snapshot fetches* (no cursor), cached with their fetch time, evicted LRU, refreshed when viewed after 30 min.
  Membership: an occurrence is in the union of scopes, removal only within the scope that reported it.
- **Rounds are staged**: all pages of a round applied to a staging copy, then data and final cursor published together
  and written to the cache atomically. Tombstones are their own message (Google `status: cancelled` with only ids,
  Graph `@removed`), applied idempotently, cancelled exception slots kept on their series.
- **Subscriptions**: 200 with a complete parse replaces that subscription's snapshot, 304 keeps it, a failed or
  truncated parse keeps the last good snapshot and marks it stale with the reason.
- **Graph**: `Prefer: IdType="ImmutableId"` on every call, calendarView delta per calendar, verified for primary and
  secondary calendars on personal and work accounts before release, where a calendar does not support it, paged
  calendarView snapshots on the timer.
- **Identity**: an internal account UUID bound to Google `iss+sub` / Microsoft `tid+oid` (from the validated ID token),
  email/UPN only labels.

## C. Writes

- **Edit sessions**: the picker and edit card change a preview overlay, the picker commits once when it closes
  (Enter / click away), Esc discards, title and place commit on blur or after 1 s idle. One commit = one operation.
- **Outbox** (durable, `calendar-outbox.json` in local_dir, separate from the cache): operation id, logical event key,
  base version, field-level patch, state `pending | sent-unknown | done | conflict | failed`. Per event, operations run
  in order, pending patches overlay confirmed data in every view. Creates use a client-made id (Google `id`, Graph
  `transactionId`) so a retry after a lost response is not a duplicate. 412: re-read, three-way compare, fields changed
  on both sides marked as a conflict on the edit card, never a silent overwrite.
- **Delete with undo**: hidden at once, the remote delete sent when the 5 s undo ends (or at quit/restart from the
  outbox), undo cancels it. Deleting a meeting one organises says it sends cancellations.
- **Moving between calendars**: Google's own `events.move` within one Google account. Elsewhere the event is made anew in
  the other calendar, and taken away from its own only once it is made there (`Op::waits`). Refused, or that account
  disconnected first, it is where it was. One only Glance has (local, or not sent yet) is carried by the change and put
  back from it (`Origin`). Those with guests or a meeting do not leave their account (`store::movable`).
- **Capabilities per event**: edit time/title/place, delete, move, provider colour, local colour, from the provider's
  rights (Google accessRole, event type, Graph canEdit, isOrganizer) intersected with the owner's rule (meetings by
  others: colour only).
- **Colour**: Google `colorId` (provider), local calendar in its file, Outlook and meetings by others where the provider
  cannot keep it: a *local colour overlay* kept by Glance (no MailboxSettings permission asked).
- **Notifications to attendees**: Google `sendUpdates=all` for events with attendees (as Google's own UI does when the
  organiser saves), Graph sends them itself.
- **Recurring edits**: 仅此日程 / 此日程及以后 / 所有日程 chooser on the event's card. From a time on as Google does it:
  the series is ended before it (UNTIL) and gone on with as a new one (a new UID, as many times left as there were, the
  exceptions and EXDATEs from it on with it). Not offered of an event with guests or a meeting: the new one would have
  neither. Every edit is `edit::apply`, made once to what is shown and again to what is written, by the same new UID.
- **How an event repeats** (`calendar::repeat`): the rules Glance sets, read from an RRULE only where it says no more
  than they do (else 自定义规则, kept as it is till another is chosen). A new rule keeps the exceptions and EXDATEs whose
  slots it still makes and drops the others (said in the lane's undo line). Moving a series moves its BYDAY and the rest
  of its rule with it. While it is chosen it is a preview (`store::preview`, seen by the lane and the card through
  `store::seen` alone: reminders and writes read `store::snapshot`), made as the plate is put away.

## D. Local calendar file

`本机日历.ics` in config_dir (roaming, the user's own data like 待办.md). The whole document is kept, unknown properties
and components of untouched events are written back as read. Before replacing, the file's stamp is compared with the
one read, a mismatch keeps Glance's version beside it as a conflict copy (as notes and to-dos do). Recurrences and
exceptions written in RFC 5545 form.

## E. Accounts, tokens, transport

- OAuth: listener bound on 127.0.0.1 before the browser opens, random state + PKCE per attempt, exact callback path,
  bounded request size and read timeout, wrong or stale requests answered and ignored while waiting, 5 min deadline,
  a cancel. Microsoft: public client, redirect `http://localhost` registered (any port matches for localhost).
- Google in Testing status: refresh tokens expire after 7 days, release needs production status + verification
  (privacy page, domain, scope justification, demo video). Granted scopes checked at sign-in.
- Refresh tokens and secret subscription URLs: DPAPI (current user) in local_dir, never roaming, refreshes serialised,
  a replaced refresh token stored atomically, revoked/interaction-required shown as 需要重新登录, not retried in a loop.
  Disconnect: bump the account generation (late results dropped), cancel its work, purge token, cache, outbox, overlays,
  reminder state, withdraw its toasts, Google revoke, Microsoft local sign-out.
- Logs and diagnostics never hold URLs with queries, event text, codes, tokens or response bodies.
- Transport: a `net` module over WinHTTP: method, headers, body, response status + headers (ETag, Last-Modified,
  Retry-After, Location) + bytes, typed errors, per-call size limit and deadline, redirects followed only to the same
  origin for authenticated calls, continuation links checked against the provider's origin, backoff with jitter. Work
  per account on its own task so a slow subscription or a waiting sign-in blocks nothing else.

## F. Store, projection, wake-up

- `calendar::start()` loads the cache and local file before anything shows, publishes an immutable `Snapshot` (Arc)
  under a short lock, consumers read the latest Arc. Expansion and parsing never under the lock.
- A pure projection `calendar::project(&Snapshot, &to-dos, zone, range, now)` gives per-day slices (events and dated
  to-dos, multi-day labels), dots, next-up/after, ongoing/soon/past, completeness and staleness per source, errors.
  The lane, picker dots, widgets and reminders all use it.
- Change path: a dedicated panel message (as LYRIC has) that marks the panel and widgets for redraw, plus a timer for
  time-driven states (join button windows, countdowns, midnight, zone change, resume).
- Settings (config): accounts list (UUID, provider, label), per-calendar shown/colour/name overrides, default calendar
  key (with the rule: account's primary, else local, when the chosen one goes away, back to that rule), lunar, holidays,
  dated to-dos in calendar, week start, reminder lead and all-day time, whether all-day events remind.

## G. Reminders

A typed source (`Todo(key) | Event(OccurrenceKey)`), UTC trigger instants for timed events, local date rules for to-dos
and all-day events, delivery state keyed by identity + trigger, not by text. Sources report not-loaded / available /
unavailable, an unavailable source is not cancellation. Declined meetings and hidden calendars are not reminded.
Calendar toasts: 加入会议 (meetings), 稍后提醒, open. Missed meeting reminders after the meeting ended are dropped.
Provider-side reminders are not used (Glance's own lead time).

## H. Holidays

`holidays.json` from glancepc.com: `{ revision, years: { "2027": { status: "published" | "unknown", off: [{ name:
[zh, en], from, to }], work: [...] } } }`, with `holidays.json.sig` beside it, signed with the update key under its own
message domain ("Glance holidays" + revision, `scripts\update-signature.ps1 -Holidays`). A revision never goes back.
Asked for when the holidays are first marked, then daily, hourly after a failure or a bad signature. A table taken is
kept with its signature in local_dir (`holidays`) and checked again when read. The build embeds every year published
at build time (`src\calendar\holidays.json`, the same bytes the site serves), a year not covered is "unknown", shown
without tags.

## I. Rest of the suite

The agent interface gets its own calendar permission (off by default, chosen calendars, field policy) when it is
added, the phone/web remotes get no calendar data (their schemas say what they carry). Not in this branch.

## J. Google and Outlook as built

- `calendar::oauth`: the sign-in (loopback on 127.0.0.1, and on [::1] at the same port where it binds, PKCE S256, a
  state per attempt, path `/` only, 16 KB and 5 s per request, 5 min deadline, cancel). Google's redirect is
  `http://127.0.0.1:<port>/`, Microsoft's `http://localhost:<port>`. Who signed in is read from the ID token (audience
  Glance's client, Google's issuer), which came straight from the token endpoint over TLS (OIDC Core 3.1.3.7).
  Google's granted scopes are checked, a sign-in without both calendar scopes is refused. The sign-in gives tokens
  alone: the settings connect the account as it ends, among the accounts there are then, and a sign-in cancelled (or
  under way as the settings close) keeps nothing. The browser's page says the authorization is done, not that the
  account is connected (Glance says that).
- `calendar::account`: settings hold `calendar_accounts` (key, provider, email label, a hash of `iss+sub` /
  `tid+oid`). In `local_dir\calendars`: `<key>.token` (the refresh token, DPAPI with its own entropy) and `<key>.json`
  (each calendar's id, name, colour, primary, writable, cursor, window start, events as the provider's JSON, then the
  outbox and Outlook's colour overlay). One thread per account: outbox first, then every calendar read. A calendar
  refused (a shared one whose sharing changed) keeps its last data and is read whole next, the others are read still.
  A round failing otherwise publishes nothing new (the last good data stays shown, marked stale). Read every 5
  minutes, at once after a change. After a failure: a minute, doubled each time to at most 15 minutes, never sooner
  than a 429's Retry-After, and no call before then even for a change made. A token refused once is had anew, a refresh
  refused (`invalid_grant` and the like) is 需要重新登录: shown on the account's row and as the calendars' red dot, not
  retried till the account is signed in to again (the same account signed in to again replaces its token).
  Disconnected, its calendars go from the store and its files from the folder at once, its thread tells Google to take
  the token back and ends. Files of accounts the settings do not have are removed as Glance starts. The language
  states are said in is kept by `follow_settings`, so no account lock is held while the settings' is taken.
- Events are told as VEVENTs: Google's series with their rules, exceptions by RECURRENCE-ID (their own id in
  `X-GLANCE-ID`), a cancelled time (or one time declined alone) as a cancelled exception, declined meetings left out,
  another's meeting (organizer
  not this calendar, or a Google-made event type) marked `X-GLANCE-OTHERS` and read-only on the card. Graph's calendar
  view gives each time as an event of its own: the series is read by its id beside them (`outlook::read_series`) and the
  two told as one VEVENT, its rule from the pattern, the times its rule makes in the window that Graph did not give as
  EXDATEs. A date a month has not is its last day in Outlook (`Repeat::clamped`), no day at all elsewhere.
- Writes: a change is diffed event by event (UID + the slot of its RECURRENCE-ID) and kept as the event's iCalendar
  text before and after. Sending computes a field-level patch (title, place, colour for Google, start, end, rules)
  from the two. Google: create by its own id (base32hex, 409 = made already), patch, delete, an exception by its
  instance id (`<series>_<UTC start>` or `<series>_<day>` where Google gave none), `sendUpdates=all` for one's own
  events. Graph: create with `transactionId`, patch and delete by the event's id, and the id Graph gives an event made
  replaces Glance's in the changes waiting to it. A series is sent with its pattern, its start and its end together,
  a time of it by its instance's id (asked of `/instances` where not known), an EXDATE as that instance deleted. Outlook
  drops a series' exceptions as its times change, so they are sent again after it, and it is told by its rule alone
  (`glanceOut`) till it is read again. Every change waits 6 s (the lane's undo): another change to the
  same event meanwhile makes the two one, and none is left where it comes back as it was. The first change made to one
  time of a series is diffed against that time as the series has it, so only what changed of it is sent. Google's
  times and days are sent with the other kind's members empty, so a time made a day (or back) keeps nothing of the
  other. A change the provider refuses is let go of, said on the account's row and as its calendars' red dot till a
  change is taken, and the calendar read whole again.
- Not built yet: snapshot fetches of months outside the window, If-Match and the three-way conflict on 412 (a patch
  carries only the fields changed, so the last writer wins per field), the colour of another's meeting,
  withdrawing an account's reminders and toasts on disconnect.

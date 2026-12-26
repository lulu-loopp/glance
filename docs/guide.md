# Using Glance

Each feature in detail. For an overview, see the [README](../README.md).

## The monitor

- **CPU**: usage, every thread (point at one for its clock), clock (each kind's on processors with big and little cores), temperature, package power, each chiplet's temperature
- **Graphics**: usage, video memory, clock, temperature, fan, and the card's power on NVIDIA and AMD cards. Intel Arc graphics' temperature, clock, fan and power, from Intel's own driver library. A hot spot line on NVIDIA's cards (the RTX 50 series' read from the chip's own register, which their driver no longer reports) and AMD's. A VRAM temperature line, the hottest of the memory chips, on NVIDIA's cards with GDDR6X or GDDR7 memory (read from the memory controllers' registers), AMD's and Intel Arc
- **Memory**: use, its speed (and what the modules are rated for, if it runs below that), and each module's temperature
- **Network and disk**: traffic, the name of the Wi-Fi network if you like, and each drive's temperature, every drive on a line of its own
- **Processes**: the busiest programs by CPU, memory, I/O or GPU
- **Storage**: space on each drive, and the sizes of up to twelve folders you choose in the settings or drop on the panel, with how each changed in the last week and what is largest in it as the pointer rests on it
- **Motherboard**: temperatures and fan speeds
- **Battery**, on laptops: its charge, the power going in or out (on battery, what the whole machine draws) and its health
- **Time and media** (off until chosen): the time and the date (on a 12-hour clock if you like, and with the Chinese lunar date, shown by default when Glance is in Chinese), the sound's level on a track you drag, with mute, and what is playing, paused, played and skipped
- **WSL and Docker**, for developers (off until chosen): WSL 2's processors, memory and GPU and the distributions running, read from Windows alone so that no distribution is started or kept running. The containers Docker's current engine runs, each with its processors, memory, network and disk
- **Games**: while a fullscreen game runs, at the top: its frame rate, 1% low, a chart of its frame times and the screen's refresh rate. The game's own CPU, GPU, memory and video memory. Whether the graphics card is held back by its power or temperature limit (NVIDIA). How long you have played, and whether your microphone is muted

## Workbench

A second panel, for the things you reach for, on the edge you give it (the
left, say, with the monitor on the right). Size it freely and it lays its
blocks out for the room.

- **Station**: drop or paste files, pictures, text and links onto it, and
  they wait there until you drag them into another program. *Recently
  copied* keeps what passed through the clipboard (it can be paused), and
  *Recent files* lists what was just downloaded or saved. On all three, what
  you pin comes first and tags sort things by what they are, and a thing
  pinned or tagged stays. Double-click to open, as cards or as a list. What
  sits too long is cleared away.
- **Notes**, in Markdown: each note is a `.md` file in `Documents\Glance 便签`
  (or a folder you choose), so any editor opens it too. Headings, emphasis,
  to-do boxes and links show as they read: tick a box or open a link with a
  click, and the marks show only on the line you are writing. A note can be
  stuck on the desktop and written in right there. What another program
  changes in a note is read in, and nothing is written over unread.
- **To-dos**: kept in the note `待办.md` (`To-do.md` in English) as Markdown
  task lines. Type at the top to add one, with a time after @, and finished
  ones sink to the end.
- **Quick launch**: programs, files, folders and web links side by side, a
  click away, picked from every program in the Start menu, from what you used
  lately, or dragged in.
- **Time and media**: the time and the date, and what is playing. Right of
  the time, the weather now: hover over it for the forecast (the place, the
  temperature now, the next hours and the next 7 days), click it to keep the
  forecast up till you click elsewhere or press Esc. A taller widget shows the
  next hours under the time, then the next 7 days. Read from Open-Meteo every
  30 minutes. The place is Windows' location service's (allow desktop apps to
  use your location in Windows Settings > Privacy & security > Location), or a
  city searched for under Location in the module's card in the settings and
  picked from the places listed, each with the regions it lies in. The card
  also turns the weather off or switches it to °F. Offline, the last weather
  read shows, with a red dot by the time and the reason in the forecast.

- **Search**: a box that opens search where it is pressed (see [Search and quick look](#search-and-quick-look)).

![The workbench at the screen's left edge in the frosted-glass look: the time, the station with files and a link, notes, and quick launch's rail](images/workbench-en.webp)

## Search and quick look

- **Search**: press **Win+Alt+Space** anywhere (or keys of your own, or none)
  and a search sheet comes up on the screen the pointer is on, in the panel's
  look, with results as you type: apps, Windows settings and tools, folders
  and files, and Glance's own notes, to-dos, station and recently copied
  things, also by their tags. Files are found by name on every NTFS drive, from the drive's
  change journal, as Everything reads it, opened read-only and kept current
  from the moment Glance starts. A USB drive being searched can still be
  ejected safely. A sum typed is worked out (Enter copies the answer), a web
  address is opened, and **Alt+Enter** looks for the words in the browser,
  with the search engine chosen in the settings. Nothing is sent until then.
  The file index can be turned off on the settings' General page: search then
  lists no files, and Disk Organizer is unavailable.
- **Quick look**: press **Ctrl+Q** with the pointer over something on the
  station, in Recently copied or Recent files, or with a search result
  picked, and it is shown larger without opening a program. Pictures show
  whole, videos and sounds play in place, PDF, Word, Excel, PowerPoint and
  mail are shown by the previewers Explorer's preview pane uses, a folder
  shows what it holds, and several files show side by side.

## Music

What is playing, with its cover, controls, position and volume, and lyrics
that follow the song line by line, word by word where the timing is known.
Size it and it changes form: a strip of one line, a player, a card with the
lines around the one sung, and, wide enough, a stage with a spinning record
and a spectrum. Its full screen shows the lines large over smoke taken from
the cover's colours, moving with the beat. With a clear background it is a
line of lyrics floating over the desktop, and each part (the cover, the title,
the translation, the spectrum, the controls) can be switched off.

Lyrics are looked up on NetEase Cloud Music, QQ Music, Kugou and LRCLIB at
once. A local file's own lyrics come first, and a translation is shown where
there is one. Any player whose song shows in Windows' media flyout works.
NetEase Cloud Music tells its position only through the InfLink-rs plug-in,
which the settings install in one click.

![Music on the desktop as a stage: a spinning record, the song's lines with the one sung lit word by word, and a spectrum](images/music.webp)

## AI usage

How many tokens your AI coding tools spent today, how much of each plan's limits is used and when it resets, and what is left of your balance on each API platform. It reads Claude Code, Codex, Kimi Code, Qwen Code, WorkBuddy and CodeBuddy, Zhipu GLM Coding Plan and ZCode, MiniMax, Volcengine Ark Coding Plan, Google (through Antigravity), Grok (SuperGrok through Grok CLI, and the xAI API's balance) and Cursor, and the balances of DeepSeek, Moonshot AI and OpenRouter. Tokens are read from the records these tools keep on this PC. Limits and balances are asked of each platform. Where a tool is signed in on this PC (Antigravity while it runs, Grok CLI, the Cursor app, Kimi Code), its sign-in is used and nothing needs to be filled in. A platform that needs a key takes one pasted in the settings or read from an environment variable, and the key is sent to that platform alone.

Like any component, it goes on any edge of the screen or onto the desktop as a widget. The larger the widget, the more it shows: each source's limits first, then the tokens by model, then each session.

![The AI usage widget: today's tokens and their curve, Claude's and ChatGPT's 5-hour and weekly limits, tokens by model, DeepSeek's balance, and the latest sessions (made-up data)](images/ai-en.webp)

## Disk Organizer

A page of the settings, also opened from search. Each drive is drawn as a map of blocks: a block's size is the space its folder takes, its colour the kind of files (videos, pictures, games, archives and so on). Click a block to go into its folder. Beside the map are the largest files in it, or its files by type or by date. Above, show only files not modified in a year or above a size, or both at once with "Large and old files".

Drag files or folders to the foot of the page to move them to the Recycle Bin together, once you confirm. They are deleted with the current user's rights, and anything that needs more is kept and listed. The page reads the file-name index search builds, so it shows at once, without scanning the drive again.

![The Disk Organizer: drive C: as a map of blocks coloured by kind of file, the largest files beside it, and the area at the foot to gather files for the Recycle Bin (made-up data)](images/disk-en.webp)

## Nearby sharing

It speaks LocalSend's protocol: phones, tablets and computers on the same network with LocalSend (iPhones and Macs too) appear in the station. Drag a file onto one to send it, or pick files to send on the Nearby sharing page, and what is sent to you lands in the station. Turn it on in the settings' Nearby sharing page (it is off until then). Files from devices you have not trusted can be asked about each time or always declined, and paired phones are trusted. Where devices cannot find each other (on a campus network, say), add one by its IP address, the IPv6 address first across networks. A paired iPhone can send and receive files and text through the remote's web page.

## Multiple PCs

With Glance on two PCs, pair them to view one from the other. On the settings' Devices page, click Pair beside the other PC once it shows under Nearby devices, and make sure both PCs show the same six digits. If the two are on different networks, first add the other by its IP address on the Nearby sharing page.

- **Panel**: the PC's name and dots sit in the middle of the bottom bar. Scroll over the bar, scroll with Shift held anywhere on the panel, swipe sideways on a touchpad or click a dot to switch PCs, and click the name to list them all. The panel then shows that PC's readings, time and music, and can control its playback and volume.
- **Widgets**: choose PC shown in a widget's menu. A widget showing another PC carries its name and switches by the wheel or a sideways swipe.
- **Search**: every PC is searched by default, each other PC's results in a group of their own, or pick one PC in the scope. Click the download button beside a result to fetch it into the station, or press Enter to fetch and open it. AppData and folders whose names begin with a dot are not offered to other PCs.
- **Disk Organizer**: the drive picker lists other PCs' drives too. Another PC's drives can only be viewed: you can fetch files and copy paths, not move or delete them.
- **Files**: paired PCs are always among the devices to send to, on the same network or not.
- **Permissions**: open a PC under Paired devices to turn off Can view this PC, Can control playback and volume, or Accept files automatically. These decide what that PC may do on this one. Removing the pairing on either PC unpairs both.

## Devices and sound

- **Devices**: the Devices lane shows the battery of your wireless devices while they are connected: Bluetooth headphones, mice and keyboards, devices on Logitech's Bolt, Unifying and Lightspeed receivers, and Xbox controllers. A ring turns red at 20% or below. A low-battery notification is off until turned on.
- **Sound**: on the volume row of the Time and media lane or of music, rest the pointer on the device's name to open the output devices and the apps playing sound. Click a device to make it the default output, and set each app's volume or mute it on its own.

## Desktop widgets

Drag a panel away from the edge, the monitor, the workbench or music, and it
tears off as a widget that stays on the desktop: pulled by one block's
heading, that block alone, otherwise the whole panel. Size it by any edge or
corner and it lays itself out for the room: the monitor's lanes, tiles, a
chart with the figures beneath, a strip, or a few rings, each turning
smoothly into the next. Bring it near an edge of the screen and it shows
where it would stick. Let go and it sticks there, as large as it is, and
slides along the edge as you drag it. Throw it off the screen to put it away
(the tray icon's menu brings it back). Hover over it for its row of buttons (rest on one, and it says what it does):
the frame rate of the window in front (for a game Glance does not recognise as
one), the settings, a pin that locks its place and size, click-through, and
put away. With click-through on, clicks reach what is behind. To turn it off,
rest the pointer on the widget a moment and press the one button that shows.
Right-click it for the same, or to keep it
on the desktop under your windows rather than above them (Win+D shows it with
the desktop), to put it away, or for the settings. Widgets come back where you left them when Glance
starts, in the panel's look.

![Widgets on the desktop in the frosted-glass look: the panel's lanes, tiles, a chart, a strip and rings](images/widgets-en.webp)

## The overlay

A few readings floating over the screen, all the time or only while a game
runs. Laid out as a card (the frame rate large, its
last minute charted beside it, the rest in tiles) or as a strip of one to
three rows, on tinted glass: dark or light by what is around it, just enough
for every figure to read (what is behind is not blurred: that would cost a
game frames). Drag it into place, drag its
edges to size it. Hover over it for the same row of buttons a widget has (the
frame rate of the window in front, the settings, lock, click-through, close)
its right-click menu has them too. Turn the mouse wheel
over it, or use the slider in the settings, to make the glass clearer, down
to the figures alone over the screen. With click-through on, clicks reach the
game behind. To turn it off, rest the pointer on the overlay a moment and
press the one button that shows. Choose what it shows
group by group, as for the panel (frame rate, CPU, GPU, memory, video memory,
download and upload, microphone, the time), each group's figures one by one, and drag
the groups into the order you want.

![The overlay as a card: the frame rate large, charted beside it, the CPU and GPU in tiles](images/overlay-card-en.webp)

![The overlay as a strip, in one row](images/overlay-strip-en.webp)

Frames are counted from Windows' own event tracing: nothing is injected into
a game and its process is never opened, so anti-cheat has nothing to object
to. Games using DirectX are covered. Vulkan and OpenGL games show no frame
rate yet.

## The phone remote

From bed, with the PC still downloading: a small app on your phone turns
its screens and case lights off, sets the volume and each monitor's
brightness, pauses or skips what is playing, changes the power mode, puts
the PC to sleep, and shows how warm it runs. Night mode does the first
three at once, and ends at a touch of the mouse.

- **Turn it on** in the settings, under *Phone*. It is off until then, and
  Glance itself never opens a port: the remote is a second small program
  (`glance-remote.exe`) that runs as you, never elevated, and is let
  through the firewall for the local network only.
- **Get the app** at [glancepc.com/app](https://glancepc.com/app) (Android
  8.0 and later, an APK attached to each release here). An iPhone can use
  the web page the remote itself serves, until there is an app for it.
- **Pair** by scanning the code the settings show. Each phone gets a key of
  its own, good for that phone alone, which the settings can remove. Every
  request is signed with it, nothing goes through a server, and nothing
  works from outside your network.
- **On the PC too**: the right of the settings' *Phone* page is the app itself, pressed and slid there. The colours you keep for the lights are kept on the PC: the phone and the PC show the same ones.
- **Lights**: a motherboard's and a graphics card's lights are set through
  [OpenRGB](https://openrgb.org), an open-source program under the GPL,
  which is downloaded from its own project (about 22 MB) only when you turn
  *Control the lights* on, and removed when you turn it off. A Thermalright
  cooler's display goes out with them.
- **Laptops**: the app draws a laptop, and its lights are the light under
  its keys (ASUS laptops, for now): its levels, and on a keyboard that takes
  a colour, its colour and what it does, with no need of OpenRGB. With the
  screens put out the laptop does not stand by: touch it and they are on,
  without signing in again.
- The web page is served over plain HTTP: use it only on a network you
  trust. The app's requests cannot be forged or replayed by someone
  listening, but what the PC answers (temperatures, the song playing) is
  not hidden from them.

## AI tools

Turn on "Let AI tools read this PC's information" on the settings' General page (it is off until then), and Claude Code, Codex, Cursor and other MCP clients can read what Glance already knows: its readings and their history, the busiest programs, the drives, and from its file-name index the sizes of folders, the largest files and files found by name. It only reads: nothing is changed or deleted through it. It is offered on this PC alone, over MCP (stdio) or the `glance-cli` command line, with no network port. "Connect an AI tool" copies a prompt to send to the AI tool, which then adds Glance itself. An AI tool may send what it reads to its model provider.

## Use

- **Open the panel**: push the pointer against the screen's right edge (the
  push needed, where the panel appears, how many columns it takes and how
  large it is are in the settings). The settings' *Layout* page shows your
  screens as Windows arranges them: drag the monitor, the workbench or music
  onto any edge, several onto one if you like. An edge holding nothing opens
  nothing. A deliberate push is needed, so scroll
  bars at the edge stay usable. With several screens, the settings show them
  as they are arranged: click an edge of any of them, left, top or right, for
  the panel to open from it, and again to turn it off. Where an edge leads on
  to another screen, rest the pointer on it for half a second instead. Or press **Ctrl+Alt+G** (or a shortcut of your own),
  which opens it at the pointer and closes it again. A short guide shows
  this on the first start, and the General page shows it again.
- **Search**: **Win+Alt+Space** opens search, and **Ctrl+Q** looks at the
  thing under the pointer or the result picked (see
  [Search and quick look](#search-and-quick-look)).
- **Games**: while a fullscreen game runs, a Game lane comes at the top of
  the panel. For its frame rate over the game itself, set "Show the overlay"
  to "While gaming" under Overlay on the settings' Monitor page. Over a fullscreen game, borderless
  or exclusive, the settings choose what may open the panel (the shortcut
  only, by default: a push into the edge may be an accident mid-game). With
  several screens, a borderless game holds back only the edges of its own. A game
  set to exclusive "Fullscreen" steps out while anything shows over it, as
  Windows works, and comes back when the panel closes. Windowed games are
  covered as anything else is.
- **Choose what it shows**: in the settings, each module (CPU, each graphics
  card, memory, network, disk…) opens to its own items, each switched on or
  off. Drag modules to change their order. WSL and Docker are off until
  switched on.
- **Close it**: move the pointer away, or press Esc.
- **Size it**: drag the panel's edges, as soon as it opens.
- **Keep it on the desktop**: drag the panel away from the edge and it tears
  off as a widget (see [Desktop widgets](#desktop-widgets)), onto another
  screen too.
- **Pin it**: the pin in its bottom bar keeps it open while you work elsewhere, and open again when Glance starts.
- **At a glance**: hovering over the tray icon shows the CPU, graphics and
  memory in brief. A heat alert (off unless you turn it on) tells from the
  tray when the CPU or a graphics card stays at the temperature alert for
  30 seconds.
- **Settings**: right-click the tray icon, or start Glance again. The settings
  window works with the keyboard as well (Tab, the arrow keys, Space).
- **Update**: once a day Glance asks its own site (glancepc.com), and GitHub
  and its mirror on Gitee, for a new version, using whichever it can reach.
  Asking its site, Glance says which version it is, whether this is a new
  install's first asking, which version it was updated from, and how many
  weeks it has been on this PC. The site counts those, to know how many
  copies run and are kept up to date. Nothing tells one PC from another:
  no name or number is sent, and the site keeps no address. When one is out, the tray says
  so and the settings offer it. Glance downloads the installer and runs it only if it carries
  Glance's own signature (the `.sig` beside it on the release) or is signed by its publisher.
- **Uninstall**: from Windows' Apps list, or from the settings. It removes
  Glance, its scheduled tasks and its settings, and asks whether to remove the
  PawnIO driver too (other monitoring tools may use it).

## Where to install

Glance starts with administrator rights without asking
only from a folder no ordinary program can change: Program Files (the
default), or a new folder at the root of a drive, such as `D:\Glance`. The
installer explains if you choose somewhere else. Installed there, Glance asks
for administrator rights at every start and cannot start with Windows.

## Network and privacy

No account, no ads, and nothing personal collected. Glance goes online only:

- once a day, to ask Glance's own site, GitHub and Gitee for a new version, which the settings can turn off (what it says is under "Update" in [Use](#use))
- to look up lyrics while music plays
- to fetch files when first needed, such as the full screen's typeface and OpenRGB for the lights
- to send the diagnostics and reports you choose to send from the settings, shown to you whole first, with a few words of your own and screenshots if you like, and followed as a conversation with the author's replies
- to ask a platform for its limits and balance once you turn on that source of AI usage, its key sent to it alone
- for the phone remote, nearby sharing and paired PCs, if you turn them on, which talk to your own devices directly, through no server

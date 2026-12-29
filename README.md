# airsplice-system-test

Runs the four Airsplice tools together, with one show open in all of them,
and checks what reaches the stage. It can also keep the show running for
hours and watch what the tools use (a soak test).

```
Lighting ──DMX (Art-Net)──▶ Player ───OMT──▶ Display
    │
    └────OSC────────────▶ Graphics ──OMT──▶ Display
```

The test sends GO and BACK to Lighting over OSC, as show software would
(or presses them on its keyboard with `--keys`, as an operator would),
and after each checks:

| What | How it is read |
|---|---|
| The DMX Lighting sends | an Art-Net listener beside Player's |
| What Player and Graphics send | the tools' own OMT receiver (`airsplice-omt`) |
| What each Display shows | its screen |
| That every tool is still running | its process, and its log for panics |

The tools are the real binaries, unchanged. Nothing is mocked and the test
has no back door into them: it writes the settings each tool keeps between
launches, starts them, presses keys and watches.

## The show

`show/show.airsplice` is the whole show in one file, as the tools share
it: Player's playlist, Graphics' project, Lighting's patch and cues, and
Display's section. A `test` section beside them says what should be on
stage after each key press:

```yaml
test:
  steps:
  - name: GO 1 Open
    press: go              # go (Space) or back (Shift+Space), in Lighting
    within: 6              # seconds allowed
    hold: 0                # seconds the show then stays like this, watched
    expect:
      dmx: {101: 255, 1: 1, 3: 255}       # universe 1, by address
      player: {color: '#FF0000'}          # or black, playing, sound
      graphics:
      - {at: [200, 610], color: '#2ED3C2'}
      - {at: [1120, 60], clear: true}
```

`player` and `graphics` are checked twice: in what the tool sends over
OMT, and on the screen of the Display showing it. A step passes when
everything it expects is there at once, and its time is from the key press
to that moment.

What the show covers:

| Link | Carried by |
|---|---|
| Lighting to Player | DMX: an Airsplice Player fixture picks the clip, its mode, and the picture's level |
| Lighting to Graphics | the cues' OSC: take, take out on a layer, all out |
| Player to Display | OMT: stills, a looping film with sound, black |
| Graphics to Display | OMT with transparency: a strap that fades in and out, a running clock |
| Lighting itself | fades, a follow, tracking, BACK |

A step can also name the cue to go to (`cue: 12`), so that one lost press
does not put every later step a cue out, and `press: save` saves in every
tool part way through. A long show uses both: see A show day.

To test something else, change the show. Open it in the tools to edit it
(they keep the `test` section), or edit the YAML.

## Running it

It runs on Linux, and is written for macOS (see On a Mac). The four tools' repositories must be checked out beside
this one, as `player`, `lighting`, `graphics` and `display`. The crates they share are in
[airsplice-common](https://github.com/airsplice/common), which Cargo fetches.

```sh
cargo run --release -- build              # build the four tools
cargo run --release -- run                # the show twice, about 40 seconds
cargo run --release -- soak --for 8h      # the show over and over
cargo run --release -- level short        # several of these in a row: see Levels
```

| Command | Does | Stops |
|---|---|---|
| `build` | builds the tools in release into `target/apps`, leaving their own `target` folders alone | |
| `run` | goes through the show, twice unless told | at the first step that fails |
| `soak` | goes through the show for an hour unless told | when the time is up, or a tool exits |
| `stress` | goes through a heavy show of its own for half an hour unless told, under pressure and with faults (see Stress) | when the time is up, or a tool exits without being killed |
| `day` | goes through a whole show day of its own, eleven hours unless told, holding between cues as a day does (see A show day) | at the end of the day, or when a tool exits without being killed |
| `level <name>` | runs several of the above one after another (see Levels) | at the first part that fails, unless told to keep going |

| Option | Meaning | Default |
|---|---|---|
| `--passes <n>` | times through the show | `run`: 2, `day`: 1 |
| `--for <time>` | how long to keep going: `90s`, `30m`, `8h`, `2d` | `soak`: `1h`, `stress`: `30m` |
| `--sample <time>` | how often the tools are measured | `5s` |
| `--show <file>` | the show | `show/show.airsplice` |
| `--binaries <dir>` | where the tools' binaries are | `target/apps/release` |
| `--out <dir>` | where the run is kept | `runs/<date and time>` |
| `--keys` | press GO and BACK on Lighting's keyboard, not over OSC | OSC |

The exit status is 0 when the run passed, 1 when it failed and 2 when it
could not be run. Ctrl+C ends a run early and still writes its report.

### What it needs

Besides what the tools need to build (see `player/xtask/linux.Dockerfile`):

| Package (Debian, Ubuntu) | For |
|---|---|
| `xvfb` | an X server for each tool, with no screen |
| `mesa-vulkan-drivers` | a software GPU, where there is no real one |
| `dbus-daemon` | a session bus; without one Player's media controls panic a thread, which fails the run |
| a font, such as `fonts-dejavu-core` | the tools' text |
| `pulseaudio` and `libasound2-plugins` | a silent sound device that keeps time |

No sound card is needed: the rig runs a sound server of its own with one
silent output, which takes sound at the speed it would be heard, as a card
does. That matters because a player keeps time by how much sound its
device has taken. Without `pulseaudio` the tools play into ALSA's `null`
device, which takes all it is given at once: Player's clock then runs away
with a film, every frame is late and none is paced, and the report says
so under what it ran with. `AIRSPLICE_TEST_PULSEAUDIO` names another
`pulseaudio`, with any options it needs. Set `AIRSPLICE_TEST_SOUND=system`
to use the computer's own sound.
`AIRSPLICE_TEST_NO_BUS=1` starts no session bus and hides any the
computer has, to try the tools as they start on a machine without one.
`AIRSPLICE_TEST_XVFB` names another Xvfb, with any options it needs.
`AIRSPLICE_TEST_UPSCALING=1` switches on Player's upscaling, on every
system: its own window then draws a film smaller than the window through
the upscaler. The rig does not look at that window.
`RUST_LOG` is passed to the tools (`warn` unless set).

UDP port 6454 (Art-Net), UDP 8100 (Graphics' OSC) and TCP 6400 and up (OMT)
must be free, so stop any Airsplice tools already running on the computer.
On Linux the test's Art-Net stays on the computer: Lighting is told to
send it to `127.255.255.255`, which reaches every listener there and no
network, and the stress test's stray Art-Net goes the same way. Broadcast
as a desk sends it, the stress test puts hundreds of packets a second on
every network the computer is on, and over Wi-Fi that is enough to take
the network down. `AIRSPLICE_TEST_DMX=network` broadcasts it instead, to
test that path: then other Art-Net devices on the network see the test's
levels, so not on a show network, and not over Wi-Fi. A Mac has no such
address and always broadcasts, and sACN (`festival --sacn`) is multicast
to the network on both.

## Levels

A level is a set of runs, shortest first, each kept in a folder of its
own under the level's, with a `summary.md` of them all.

```sh
cargo run --release -- level smoke
cargo run --release -- level long --light --keep-going
```

| Level | Takes about | Runs | For |
|---|---|---|---|
| `smoke` | 2 minutes | the show, twice | every push |
| `short` | 25 minutes | the show six times; the heavy show ten times, with each fault once; the show day at 120 times its speed, with three faults | before a merge |
| `long` | 2 hours | half an hour of stress; half an hour of soak; the show day at 20 times its speed, with five faults and a receiver coming and going | every night |
| `day` | 11.5 hours | the show, twice; then the show day as long as it is, with five faults and a receiver coming and going | before a release |
| `festival` | 12 hours | the show, twice; then the festival as long as it is, with eight faults, two receivers coming and going and stray packets | before a big show |

| Option | Meaning |
|---|---|
| `--light` | the festival with 4 universes and 1280 by 720 pictures; the stress and day parts with 1 universe, 1280 by 720 pictures, 1 extra receiver and 300 stray packets a second: for a computer with no GPU |
| `--keep-going` | run every part even after one has failed |
| `--out`, `--binaries`, `--keys` | as for the other commands |

The exit status is 0 only when every part passed.

## A show day

`soak` proves the tools can go round a short show for hours. A real day
is different: a couple of hundred cues, each run once, with minutes of
nothing between them. `day` writes such a show and runs it.

```sh
cargo run --release -- day                          # eleven hours
cargo run --release -- day --speed 60               # the same day in about 25 minutes
cargo run --release -- day --hours 3 --faults 4     # a shorter day, with faults
```

The day is half an hour of doors, then a session about every hour, then a
goodnight and a blackout. A session is:

| Step | Lighting | Player | Graphics | Held for about |
|---|---|---|---|---|
| House to half | the house fades down in 5 s, timed | the interval slide | everything out | 30 s |
| Sting | dark | a short film, looping, with sound | | 20 s |
| Speaker on | the speaker's look in 2 s, timed | the speaker's first slide | the speaker's strap and the clock | 45 s |
| Strap out | | | strap out | 4 min |
| Talk look, eight times | the set and sides move in 4 s | the next slide | | 3.5 min each |
| Video roll | low | a 1080p film, looping, with sound | | 4 min |
| Questions | house up | the first slide again | the strap again | 5 min |
| Walk-off | full | | strap out | 1 min |
| Interval | the interval look | the interval slide | the ticker | 4 min |
| Interval chase | two cues that follow, and a third to rest on | | | 5 min |
| Save | | | | |
| Interval, settle | an 8 s fade | | | 4.5 min |

Eleven hours is 11 sessions: 225 cues, a playlist of 37 entries, a strap
for each speaker. The rig is 2 universes of dimmers in six groups (front,
back, two sides, house, set), and a cue moves only the groups that
change, so the cue list tracks as a real one does. Steps go to their cue
by number.

While a step holds, the stage is looked at every second: the DMX, what
Player and Graphics send, and what the Displays show all have to stay as
the step expects. Something wrong for more than six seconds fails the
hold (a film's loop point or one late picture does not). The tools are
measured through the holds as at any other time.

| Option | Meaning | Default |
|---|---|---|
| `--hours <n>` | how long the show is, 0.25 to 48 | 11 |
| `--speed <n>` | run the holds this many times faster. Fades, follows and films keep their own time, so a fast day is a hard run of a big show, not a long quiet one | 1 |
| `--faults <n>` | freeze, or kill and restart, a tool this many times, spread through the day | 0 |
| `--universes`, `--size`, `--flood`, `--viewers`, `--freeze`, `--seed` | as for `stress` | 2 universes, 1920x1080, the rest off |

Growth in memory, threads and open files is judged from the start of the
second session, when every kind of clip and graphic has been on once. A
day too short for a second session is not judged for growth.

## A festival

The show day is a long day on a small rig. `festival` is a big rig
worked hard: act after act, each a changeover and then a set of ten
songs, and every song four looks and two bursts of eight cues that
follow each other 0.4 seconds apart, faster than they fade.

```sh
cargo run --release -- festival                        # 11 hours, as long as it is
cargo run --release -- festival --speed 60 --faults 8  # the same day in about an hour and a half
cargo run --release -- festival --hours 2 --speed 60 --universes 4 --size 1280x720
cargo run --release -- festival --sacn                 # the lights over sACN
cargo run --release -- festival --screens              # a second Player and two more Displays
```

| | The show day | The festival, 11 hours |
|---|---|---|
| Rig | 924 dimmers | 16 universes of fixtures from the console's own library: 328 moving washes (12 channels, 16-bit pan and tilt), 204 RGBW pars and 16 tubes of 32 pixels |
| Cues | 225, each moving a group's level | 2,232, moving colour and position as well as level: a chorus sets 96 values on every tube |
| Pace | a cue every few minutes | 1,600 of the cues follow the one before in 0.4 seconds |
| Pictures | two short films looping, and slides | a film through each set, a different codec for each act: H.264, AV1 and VP8 at the size of the canvas, H.264 in 4K when the canvas is 1080p, and HEVC and VP9 on a Mac |
| Graphics | a strap a speaker, a clock, a ticker | a strap an act, a clock, a ticker |

The films are a moving test pattern with a tone, made with `ffmpeg` the
first time and kept in `target/media` (`AIRSPLICE_TEST_FFMPEG` names
another ffmpeg). Each is as long as a set lasts at the speed of the run,
an hour at most, so a set never sees its film loop: an 11 hour festival as
long as it is makes four films of 46 minutes, about 17 GB. `--film` sets
another length.

Steps go to their cues by number and check the first and last fixture of
every group: level, red, white and pan. A burst is one step: GO on its
first cue, then the rest cue's look within 18 seconds. The rest cue alone
moves the group's white, so a burst still running cannot be taken for one
that has finished.

`festival` takes the options of `day`, with 16 universes unless told, and:

| Option | Meaning | Default |
|---|---|---|
| `--film <time>` | how long each film is | a set at this speed, an hour at most |
| `--sacn` | the lights over sACN, multicast, a group for each universe; Player follows universe 1 | Art-Net |
| `--screens` | a bigger rig, with more than one screen feed (below) | one Player, two Displays |

`--screens` adds a second Player, `player-2`, and two more Displays, so
eight tools run at once. The second Player has its own settings and X
server, shares over OMT as "Airsplice Player Two", takes OSC on port 8001
and follows the same DMX universe as the first (Art-Net universe 0, or
sACN universe 1) from address 11, where the first is at address 1. The show
patches it as channel 51 and, in each set, plays it a different film from
the first one's: the next in the rotation. In a changeover both show the
holding slide. `display-player-2` shows the second Player, and
`display-player-b` shows the first Player again. A step's `expect` can
say `player2`, which has the same keys as `player`; it is checked on the
second Player's OMT and on `display-player-2`, and `player` is also checked
on `display-player-b`. The new tools are sampled and reported like the
others, and the faults go round them too (sixteen kinds, not ten). The
films are one test pattern in several codecs, so the two Players' pictures
look alike: that they play different films is checked in the DMX, not in
the pictures. Without `--screens` nothing changes.

What it does not do yet is under [Not yet](#not-yet).

## Stress

`run` and `soak` use a small show, gently: a handful of channels, one key
press every few seconds, nothing else on the network. `stress` is the
opposite. Every pass ends with all the tools saving the show at once, as
`run` and `soak` do too.

```sh
cargo run --release -- stress                 # half an hour
cargo run --release -- stress --for 8h --faults 5
cargo run --release -- stress --universes 1 --size 1280x720 --viewers 1   # a small computer
```

| Pressure | What it does | Option | Default |
|---|---|---|---|
| A heavy show | dimmers filling whole universes, all moving in every cue; a 1080p film with sound; graphics on four layers with a clock, a ticker and a data field; a chase of cues that follow each other | `--universes <n>`, `--size <WxH>` | 4 universes (1,948 dimmers), 1920x1080 |
| Hammering | GO and BACK pressed 12 and 16 times, 40 ms apart; the show must still end on the right cue | in the show | |
| Stray packets | OSC to Player's, Graphics' and Lighting's ports and Art-Net on universes nothing listens to: well formed, malformed and plain noise | `--flood <a second>` | 600 to each |
| A crowd | extra OMT receivers on Player and on Graphics, connecting and leaving every few seconds | `--viewers <n>` | 3 on each |
| A changing data file | the CSV behind a graphic rewritten five times a second | with the heavy show | on |
| Faults | part way through a pass, a tool is frozen (as a stalled disk would) or killed without warning and started again; the stage must come back as it was | `--faults <passes>`, `--freeze <time>` | every 2 passes, 3 s |

Faults go round the tools in turn: freeze Player, restart the Display
showing Player, freeze Lighting, restart Player, freeze Graphics, and so
on, ten kinds in all, so a run needs 10 passes with `--faults 1` (20 with
the default) to try each once. After a fault the test waits up to 45
seconds for everything the current step expects, and records how long it
took. A killed Graphics has nothing on air until cues take it again, so
what it shows is not judged for the rest of that pass.

`--seed <n>` repeats the same strays and the same comings and goings.
The pressure options also work with `soak`, where each is off unless
given: `soak --for 8h --flood 600` is a long run of the small show in a
noisy network.

The heavy show also times two fades on the wire, from the first DMX
level that moves to the last, and fails a step whose fade is more than
0.3 s from the cue's time or steps backwards.

A pass that goes wrong leaves the stage somewhere the next does not
start from. The test then presses BACK to before the first cue and takes
all graphics out, so one failure is one failure and not every pass after
it. The report says how often it had to.

## On a Mac

The `smoke` level passes on a Mac with three monitors (Apple silicon,
25 December 2026): every tool's lints and tests, and the show twice with
both Displays checked. The heavier levels, Save in the tools (which needs
Accessibility) and `--keys` have not been run there yet.

```sh
cargo run --release -- build
cargo run --release -- run
```

| Difference from Linux | Why |
|---|---|
| The tools open on your desktop, and sound plays | there is no spare screen to give each one |
| macOS asks for two permissions for the terminal you run it from (System Settings > Privacy & Security): Screen Recording, and Accessibility | to read what a monitor shows, and to press Save in the tools |
| Without Accessibility the run goes ahead, and the tools are not asked to save; `--keys` needs it | GO and BACK go over OSC, which needs no permission |
| A Display is started only for a monitor beyond the main one: the second shows Player, the third Graphics | a Display fills a whole monitor |
| With `festival --screens`, the fourth monitor shows the second Player and the fifth the first again | as above |
| A Display left without a monitor is not started, and what it would show is not checked. `AIRSPLICE_TEST_DISPLAY=main` gives the main monitor to the first one left without (Player's with one monitor, Graphics' with two), covering the desktop for the length of the run | as above |
| Save is Command+S | the tools' own shortcut there |
| What a monitor shows is matched to sRGB before it is compared (`sips`) | a capture is in the monitor's own colours, and a wide-gamut screen shows sRGB red as (234, 51, 35) |

`cargo run --release -- allow-keys` asks macOS for Accessibility: macOS
shows its own question and the page of System Settings opens, with the
app the terminal runs in to be switched on (add it with the + if it is
not listed). Quit that app and open it again afterwards, since a
permission only reaches an app started after it was given.

Save goes to each tool's process (`CGEventPostToPid`), so the test does
not need a tool in front and you can keep working, though anything you
type into a tool's window lands in the show.

Unknowns, most likely first:

1. The test's Art-Net listener sharing port 6454 with Player: it does,
   now that it sets `SO_REUSEPORT` as Player does.
2. Whether a key posted to a process reaches GPUI's key bindings when
   the tool is not the front app. Only Save and `--keys` depend on it.
3. A tool started with `HOME` moved finds its settings in
   `Library/Application Support` under it: it does.
4. Processor time on Apple's processors, which is counted in the
   clock's ticks and converted.

## On Windows

The Windows part of the rig was written from Microsoft's documentation
and type-checked from Linux. It has not been run: nothing in it is known
to work until someone runs it on Windows. `check`'s lints and tests are
the only part known to run there.

```sh
cargo run --release -- build
cargo run --release -- run
```

It needs what the tools need to build, and nothing else: no X server,
sound server or session bus is started, and `remote` is not available.
Stop any Airsplice tools already running first.

| Difference from Linux | Why |
|---|---|
| The tools open on your desktop, and sound plays | there is no spare screen to give each one |
| A tool's window is brought to the front for each key the test presses in it (Save, and GO and BACK with `--keys`), so leave the keyboard and mouse alone for the length of a run | Windows types only into the window in front |
| A Display is started only for a monitor beyond the main one, as on a Mac: the second shows Player, the third Graphics, and with `festival --screens` the fourth and fifth | a Display fills a whole monitor |
| A Display left without a monitor is not started, and what it would show is not checked. `AIRSPLICE_TEST_DISPLAY=main` gives the main monitor to the first one left without (Player's with one monitor, Graphics' with two), covering the desktop for the length of the run | as above |
| Save is Control+S | the tools' own shortcut there |
| Open files are the process's handles: files, and sockets, threads, events and registry keys with them | it is the count Windows keeps |
| A tool is frozen by suspending its process, and asked to stop by closing its windows | Windows has no signals |
| Each tool is told where to keep its settings with `AIRSPLICE_CONFIG_DIR` | Windows says where the settings folder is without looking at the environment, so moving `HOME` does nothing there |
| The test's Art-Net is broadcast, as on a Mac | there is no address that stays on the computer |
| The computer and its screens are kept awake for the length of a run | a screen saver would be what is read off every monitor |

Unknowns, most likely first:

1. Whether Windows lets the test bring a tool's window to the front. It
   allows that only to some programs at some times; the test presses Alt
   and tries again when it is refused, and fails the key press if that
   does not help.
2. The test's Art-Net listener sharing port 6454 with Player, and
   broadcasts sent from this computer reaching both.
3. Which of a tool's windows is its main one: the first that has no
   owner and does not fill a monitor is taken.
4. A monitor's id, which must be the one GPUI gives it for a Display to
   find its monitor: worked out here by the same rule from its device
   name (`\\.\DISPLAY2`).
5. What is read off a monitor when it shows HDR, or when a Display's
   output is given the monitor directly and is not drawn by the desktop.
6. Whether closing a tool's windows makes it save and leave within the
   three seconds it is given, and whether the tools, sharing the
   console, outlive Ctrl+C long enough to be stopped in order.

## On another computer

`remote` runs the rig on another computer from this one, over SSH:

```
cargo run --release -- remote pi@raspberrypi level short
```

The tools and the rig are built here, copied to `~/airsplice-system-test`
there, and run there; what the run prints comes back as it happens, and
its folder is brought back to `runs/<date and time>-<host>` when it ends.
Nothing is compiled on the other computer, and it needs no checkout and
no Rust: a Raspberry Pi is tested in the time the test takes, not the
time a Pi takes to build. Stopping it here stops the rig there.

| It needs | |
|---|---|
| The same system and processor as this computer, with libraries no older | the binaries built here are the ones run there. `remote` refuses a different system or processor; a devcontainer on an Apple silicon Mac (Debian, arm64) matches a Raspberry Pi 5 on Raspberry Pi OS of the same Debian release |
| SSH that lets this computer in without asking | a key of this computer's in `~/.ssh/authorized_keys` there |
| `rsync` on both | the copying |
| What the rig needs to run (see "What it needs") | or, on a Pi, `setup-pi` below |

`run`, `soak`, `stress`, `day`, `festival` and `level` can be run this
way, with their options other than `--out`, `--binaries` and `--show`,
which name folders here. `--env NAME=value`, before the command, sets a
variable for the rig there, as do the lines of `~/airsplice-system-test/env`
there (`NAME=value`, no spaces) for every run.

### A Raspberry Pi

```
cargo run --release -- remote pi@raspberrypi setup-pi
```

Once, for a Pi running Raspberry Pi OS with its desktop, logged in, and a
monitor attached. It installs nothing and asks for no password:

| It does | Because |
|---|---|
| Fetches the `pulseaudio` and `libasound2-plugins` packages and unpacks them beside the rig | the rig runs a sound server of its own; installing PulseAudio beside the desktop's PipeWire would change the Pi's own sound |
| Has each tool's X server be `helpers/xwayland.sh` | Xvfb has no GPU and the Pi's driver will not draw to it, so the tools would not start. This gives each tool an Xwayland window of its own on the desktop, drawn with the Pi's GPU, which is what there is to test on a Pi |
| Writes both to `env` there | so every `remote` run uses them |

The tools' windows cover the Pi's desktop for the length of a run. The Pi
has a GPU, so levels are run there without `--light`.

## What a run keeps

Everything is in the run's folder:

| File | Holds |
|---|---|
| `report.md` | the verdict, each step's times, and what the tools used |
| `steps.csv` | every step: pass, name, seconds, whether it passed, what was wrong |
| `metrics.csv` | every sample: seconds, subject, measure, value |
| `<tool>.log` | what each tool logged |
| `failed-NN-...png` | for the first ten failed steps, every Display's and Lighting's screen and the latest OMT pictures |
| `end-...png` | the same, when the run ended |
| `home/<tool>/` | each tool's settings folder, as it left it |

## What fails a soak

`stress` and `day` fail on the same checks.

| Check | Fails when |
|---|---|
| Steps | any step did not reach what it expects in time, or the stage did not stay that way while the step held |
| Tools | one exits, or its log has a panic |
| Memory | a tool ends more than 15 % and 32 MiB above where it began |
| Threads, open files | a tool ends more than 8 threads or 16 files above where it began |
| DMX | fewer than 30 packets a second on average, or silence for more than a second |
| OMT | the connection to Player or Graphics is lost, other than by a fault the test made |
| Faults | the stage did not come back within 45 seconds of one |
| The show file | after every tool saved it, it no longer opens, lost a section's contents, or lacks Display's monitors |

"Began" and "ends" are the medians of the first and last thirds of the
run, after a warm-up of a minute or a tenth of the run, whichever is
longer. A run with fewer than 12 samples after the warm-up is not judged
for growth, so a soak wants ten minutes at least, and hours to find a slow
leak.

On a computer with no GPU the tools draw with Mesa's software driver,
which sets memory aside when a tool starts and first writes to it some
minutes later: one step of 30 to 45 MiB, at no fixed time, and again
after a tool is restarted. A tool found drawing that way may end 48 MiB
further above where it began than the check otherwise allows, and the
report says which tools those were. A leak smaller than that is not seen
on such a computer; one with a GPU is judged without the allowance.

The report gives processor use and how often OMT pictures arrive without
judging them: both depend on the computer, and pictures are only sent when
they change.

## Reading the numbers

The rig runs the tools on X servers with no GPU unless the computer has
one Vulkan can use, so processor figures there are the cost of drawing in
software, not what a show computer would see. Growth over time, lost
connections and failed steps mean the same anywhere.

The pictures are 1280 by 720, the size of the rig's screens, so a point in
a picture is the same point on Display's screen.

Keep the computer awake for the whole of a run. A laptop that sleeps part
way through stops every tool and the test with them, and when it wakes
connections have timed out and fades have jumped. The run notices, by its
own clock and the calendar's parting, and fails saying how long the
computer slept: run it again.

On a Mac the rig keeps the computer and its screens awake itself, for as
long as the tools are up, so no screen saver comes down over them. A
closed lid or a locked screen still stops it.

`AIRSPLICE_TEST_APPS` names the folder the tools are built into and run
from, in place of `target/apps`. Give each computer its own when two of
them share this folder.

## How it works

| Module | Does |
|---|---|
| `show` | reads the show and its `test` section; turns each tool's section into the state that tool keeps between launches |
| `rig` | builds the tools; starts an X server and a settings folder for each, a session bus, and the tools |
| `screen` | the keys, and whichever of the next two fits the computer |
| `x11` | Linux: presses keys with XTEST and reads a screen |
| `mac` | macOS: posts keys to a process, reads a monitor with `screencapture`, counts a tool's windows |
| `win` | Windows: brings a tool's window to the front and types into it, reads a monitor with GDI, counts a tool's windows, freezes a process |
| `heavy` | makes the heavy show |
| `day` | makes the show day |
| `pressure` | the stray packets, the crowd of receivers and the changing data file |
| `artnet` | hears Art-Net |
| `omt` | watches a sender with the tools' own receiver |
| `stage` | one step: the key press, and what is not yet as expected |
| `procs` | a tool's memory, processor time, threads and open files: from `/proc`, on a Mac from the system's process information, on Windows from the process itself |
| `report` | the samples, the steps, the verdict and the report |

On an X server with no window manager a tool's window draws nothing until
the pointer has been over it, so the rig puts it there at the start.

## Checking a computer

One command asks everything of the computer it is run on:

```sh
cargo run --release -- check
```

For each of `player`, `lighting`, `graphics`, `display` and this
repository it runs clippy (`-D warnings`) and the tests, then builds the
tools for release and runs them together at a level (`smoke` unless
`--level` names another, `none` to leave it out). It carries on past a
failure, so one run says all that is wrong. `check.md`, in
`runs/check-<system>-<arch>`, is the page to read or to send on: what
passed, each test that failed by name, the computer and compiler, and the
branch and commit of each repository. Beside it are the logs. It exits 0
only when everything passed.

| Option | |
|---|---|
| `--only <repo>` | just that repository's lints and tests; may be repeated |
| `--level <name>` | `smoke`, `short`, `long`, `day`, `festival` or `none` |
| `--light` | passes `--light` to the level, for a computer with no GPU |
| `--no-lints` | leaves clippy out |
| `--out <folder>` | where to keep it |

This is how the systems are covered for now: by hand, on a computer of
each kind, before a release and after anything that touches code written
for one system.

| On | Lints and tests | The tools together |
|---|---|---|
| Linux | yes | yes |
| macOS | yes | yes; `smoke` has passed there (see "On a Mac") |
| Windows | yes | written, and type-checked from Linux, but not yet run there (see "On Windows") |
| Raspberry Pi 5 | yes, run on the Pi itself | yes, from another computer with `remote` (see "On another computer"); a level made for its screen and decoder is still to come |

To set a computer up: install Rust with `rustup`, clone the five
repositories side by side, and run the command from this one. The
toolchain each repository pins is fetched the first time.

`check` needs nothing of the tools to build itself, so it still runs, and
says which did not build, where one of them does not compile.

### Later, on GitHub Actions

`check` is the whole of what a hosted or self-hosted runner would be
asked to do: check the five repositories out side by side, run
`cargo run --release -- check`, and keep its folder as the run's
artifact. Hosted macOS and Windows runners have no GPU and one screen, so
there the level would be `none` or `smoke --light`; a Mac, a PC and a Pi
kept as self-hosted runners could run the full levels. Nothing in `check`
knows where it is run.

## Before a push

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo run --release -- level smoke
```

Never run `cargo fmt`: match the surrounding style by hand, as in the
tools' repositories.

## Not yet

- A run on Windows: the rig is written for it and has not been run there
  (see "On Windows").
- MIDI Show Control, Syphon and Spout between the tools.
- Pulling a network cable: everything here is on one computer.
- Sending a Display to another source part way through the show: Display
  has no remote control, so each takes the source it is given at the start.
- An operator's hands in the other tools while the show runs: the
  only GO, BACK and Save are asked for.

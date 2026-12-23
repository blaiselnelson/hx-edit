# Rigkeeper

An open-source editor for Line 6 Helix Floor presets, for Mac. It exists so a
Helix stays usable even if HX Edit stops being offered.

Rigkeeper is an independent project. It is not made or supported by Line 6
or Yamaha Guitar Group. Helix and HX Edit are their trademarks.

## What works

| | State |
|---|---|
| Open presets (`.hlx`) and setlists (`.hls`) | Tested with real HX Edit exports |
| Open backups (`.hxb`) | Tested only with made-up files |
| Change settings, bypass, snapshots' names, tempo | Tested on files |
| Add, remove, move and swap blocks; change models | Tested on files |
| Copy, reorder, import and export presets | Tested on files |
| Load an edited file into HX Edit or a Helix | **Not tried yet** |
| Back up a Helix Floor over USB | **Not tried yet by this project** |
| Write to a Helix | Not built |
| Create splits, assign footswitches or pedals, edit impulse responses or global settings | Not built |

Rigkeeper can't add dual cabs, the newer microphone-position cabs, amp and
cab in one block, impulse response blocks, loopers, polyphonic pitch models or
tone generators. It keeps them, and lets you change their settings, when a
preset already has them.

## Keeping your presets safe

- The file you open is never changed. You always save a copy.
- Before saving, the new file is read back and compared with what you see.
- Anything Rigkeeper doesn't understand in a file is kept as it was.
- Nothing in Rigkeeper writes to the Helix. The USB code it is built on can,
  but only `crates/core/src/device.rs` uses it, and only to read.

Keep a full backup made with HX Edit as well.

## Getting started

1. Download the `.dmg` file from this repository's
   [Releases](https://github.com/blaiselnelson/hx-edit/releases) page, open it,
   and drag Rigkeeper to Applications. It is not notarized by Apple, so the first time you open it macOS will stop you. Go to
   System Settings > Privacy & Security and choose Open Anyway.
2. Choose **Import from HX Edit**. Model names and setting ranges belong to
   Line 6, so they aren't included here. Rigkeeper copies them from your
   HX Edit into `~/Library/Application Support/Rigkeeper` and doesn't need
   HX Edit after that. Keep your HX Edit installer in case you change computers.
3. Open a preset, setlist or backup that you exported from HX Edit.

When it opens, Rigkeeper asks GitHub whether there is a newer release, and
shows a notice if so. If you choose **Install**, it downloads the release,
checks that it was signed with this project's key, and swaps it in for the next
time Rigkeeper starts. It sends nothing about you or your presets, never
installs anything you haven't agreed to, and works the same without the
internet.

To back up over USB, quit HX Edit, connect the Helix and choose **Back up
Helix**. The backup is a folder holding the Helix's own data. Rigkeeper can
show the presets in it, but can't turn it into an HX Edit file.

## Building

You need [Rust](https://rustup.rs) and Node.js.

    cd app && npx @tauri-apps/cli@2 build

For the command-line tool, run `cargo run -p rigkeeper-cli`. To work on the
window in a browser, run `cargo run -p rigkeeper-cli --example preview`.

| Folder | Holds |
|---|---|
| `crates/core` | File formats, editing rules, reading from the device |
| `crates/cli` | The command-line tool |
| `app` | The Mac app's shell, made with Tauri |
| `ui` | The window: plain HTML, CSS and JavaScript |
| `vendor` | Helix protocol code from TonePush |

## Tests

    cargo test -p rigkeeper-core -p rigkeeper-cli
    node --test ui-tests/*.test.js

These run on every pull request, along with the vendored code's own tests.
They need no Helix and no Line 6 files: every preset, model and reply from a
Helix in them is made up.

So they can't show that a real Helix or HX Edit accepts a file Rigkeeper
saved, that a real Helix answers a backup the way the pretend one does, that
a preset sounds the same, or that the window looks right. The Mac app's
shell in `app` has no tests of its own. GitHub only checks that it builds and
starts.

To check against your own HX Edit and exported files, follow the note at the
top of `crates/core/tests/real_files.rs`. Don't run
`cargo test --workspace -- --ignored` with a pedal connected: one of the
vendored tests writes to it.

## Contributing

Changes reach `trunk` through a pull request whose `test` check passes. A new
version number in `app/tauri.conf.json` starts a release once it is on `trunk`,
and the release waits for approval in the `release` environment.

That environment holds the private half of the key that signs updates. The
public half is `pubkey` in `app/tauri.conf.json`. If the private key is lost,
installed copies can't update themselves any more, and everyone has to download
the next version by hand.

Don't add Line 6 files, artwork or text, or presets that aren't yours to
share. `.gitignore` blocks the usual ones.

## Credits

The Helix USB protocol and model catalog code is from
[TonePush](https://github.com/crmne/tonepush) by Carmine Paolino, under the MIT
licence. TonePush is a fuller editor that can also write to the device.

Rigkeeper is under the [MIT licence](LICENSE).

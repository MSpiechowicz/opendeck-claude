# opendeck-claude

**Claude Usage** is a plugin for [OpenDeck](https://github.com/nekename/OpenDeck) that puts your Claude plan limits on Stream Deck keys. One key each for the 5-hour session limit, the weekly limit and the weekly Fable limit, with the time until each starts over. It runs on Linux as a small native binary built on the [OpenAction API Rust crate](https://github.com/OpenActionAPI/rust). It uses the login Claude Code already keeps on your computer, so there is nothing else to set up.

![keys: 5-hour 19 %, weekly 36 %, Fable 52 %, 5-hour at 81 % (amber), weekly at 94 % (red), 5-hour at the limit, no Fable limit right now, login turned down](docs/keys.png)

⬇️ **Download ready-to-install zip:** [`ClaudeUsage.zip`](https://github.com/MSpiechowicz/opendeck-claude/releases/latest/download/ClaudeUsage.zip) (always the latest version; release notes and older versions are on the [Releases page](https://github.com/MSpiechowicz/opendeck-claude/releases/latest)). See [Installation](#installation) below.

🧩 **More OpenDeck plugins:** see all of them at [opendeck-plugins.mspiechowicz.com](https://opendeck-plugins.mspiechowicz.com/).

## Keys

| Key | What it shows |
|---|---|
| **5-Hour Limit** | How much of the 5-hour session limit is used, and when it starts over. |
| **Weekly Limit** | The same for the weekly limit (all models). |
| **Fable Weekly Limit** | The same for the weekly Fable limit. When your plan has no separate Fable limit at the moment, the key says **No limit now**. |

The ring fills as the limit is used, with the percentage inside. It turns amber from 75 % and red from 90 %. At the limit the key shows **MAX** and how long until it opens again. Press a key to read the numbers again; otherwise they are read every 3 minutes and the countdowns tick on their own.

In a key's settings you can choose to show what is **used** or what is **left**, and **Use on all keys** copies that choice to every key. The panel also lists all three limits, your plan, and when the numbers were last read.

## How it works

The plugin reads the Claude Code login from `~/.claude/.credentials.json` (or `$CLAUDE_CONFIG_DIR`). It asks Anthropic's usage endpoint (`https://api.anthropic.com/api/oauth/usage`) for the same numbers Claude Code's `/usage` shows. This includes Docker sessions billed to the same plan. No active desktop session or Docker access is needed.

When the host access token expires, the plugin sends the refresh token to `https://platform.claude.com/v1/oauth/token` and atomically replaces the credentials file with owner-only permissions. This also applies to `--usage`. Keep the host login writable and sign in separately in containers that maintain their own credentials. Copying a login between machines or containers can leave stale tokens after rotation.

The usage endpoint is the one Claude Code uses; it is not a documented public API, so a change on Anthropic's side could break the keys until the plugin is updated.

## Requirements

- Claude Code, logged in with a Claude plan (Pro / Max): run `claude` and `/login` once.
- Linux, x86_64 or aarch64, glibc ≥ 2.35, OpenDeck ≥ 6.0.

## Installation

### Option A: from the zip

1. **Download the zip:** [`ClaudeUsage.zip`](https://github.com/MSpiechowicz/opendeck-claude/releases/latest/download/ClaudeUsage.zip).
2. **Install it in OpenDeck:** go to **Plugins → Install from file** and pick the downloaded zip. Don't unpack it first.
3. **Put it on keys:** find the **Claude Usage** category in the action list and drag the keys you want onto your deck.

### Option B: from source (git clone)

Needs a Rust toolchain ([rustup](https://rustup.rs)).

```bash
git clone https://github.com/MSpiechowicz/opendeck-claude.git
cd opendeck-claude
./build-zip.sh   # builds the binary and copies it into the plugin folder
ln -s "$PWD/io.github.mspiechowicz.claude.sdPlugin" ~/.config/opendeck/plugins/
pkill -x opendeck || true
setsid opendeck >/dev/null 2>&1 &
```

### Troubleshooting

- **"No login":** Claude Code is not logged in on this computer. Run `claude`, then `/login`.
- **"Login expired" / "Log in again":** check that OpenDeck can write to the Claude configuration directory. If renewal keeps failing, run `/login` in Claude Code and press a key to retry.
- **"Offline":** the numbers could not be read for 15 minutes (no network, or Anthropic's side). The keys come back by themselves.
- **Check by hand:** `target/release/claude-usage --usage` prints what the plugin reads.

## Releases (automatic)

Every push to `main` that changes the plugin folder, the Rust sources (`src/`, `Cargo.*`) or `build-zip.sh` builds a release. [`.github/workflows/release.yml`](.github/workflows/release.yml) runs the tests and builds the binary for x86_64 and aarch64 Linux. It picks the next version from the [Conventional Commits](https://www.conventionalcommits.org/) messages since the last tag and writes it into `manifest.json`. Then it builds the zip and publishes it as a GitHub Release.

```bash
cargo test --release            # unit tests + a protocol test (fake OpenDeck, fake usage server)
./build-zip.sh                  # builds the binary, then dist/ClaudeUsage.zip
target/release/claude-usage --usage   # the limits the plugin reads, as JSON
tools/make-icons.sh             # writes every icon SVG from the renderer and renders them to PNG
python3 tools/next-version.py   # prints the version the next release would get
```

## License

GPL-3.0, see [LICENSE](LICENSE).

This is a personal project, not made by or affiliated with Anthropic. Claude is a trademark of Anthropic; the spark on the plugin icon is drawn in its style only to say which service the keys are about.
